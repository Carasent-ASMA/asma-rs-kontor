"""Restore parent links removed when a lead chat is archived and reopened."""

from __future__ import annotations

import copy
import json
import os
import unittest
import uuid
from unittest.mock import patch

import test_fleet_lead_corrections as lead
from kontor_fleet import confirmation, dispatch as d, lead_goal, team


class ParentLinkTests(unittest.TestCase):
    def setUp(self):
        self.fx = self.fixture()
        self.root = self.fx.root
        self.world = self.fx.world
        self.project = self.fx.project

    def fixture(self):
        fx = lead.LeadCorrections("test_fake_paseo_ls_and_inspect_fields_match_real_rows")
        fx.setUp()
        self.addCleanup(fx.doCleanups)
        return fx

    def fresh(self):
        fx = self.fixture()
        self.fx = fx
        self.root = fx.root
        self.world = fx.world
        self.project = fx.project
        return fx

    def observe(self, fx, goal):
        assignment, placement, binding, _, _ = fx.goals[goal]
        excluded = ("red",) if binding == lead.BINDING_CHECK else ()
        fx.world.write()
        return d.dispatch(
            fx.root,
            fx.host,
            binding,
            assignment,
            placement,
            (),
            excluded,
            lambda *_: None,
            observe=True,
        )

    def accepted(self, fx, goal="build-1"):
        fx.define_goal(goal, "DEV", lead.BINDING_BUILD, lead.BUILD_BRIEF)
        self.assertEqual(fx.deliver(goal)["status"], "accepted")
        worker = fx.state(goal)["attempts"][-1]["agent_id"]
        self.assertIn(worker, fx.world.agents)
        return worker

    def requests(self, fx):
        return len(fx.world.requests())

    def messages(self, fx, worker):
        return copy.deepcopy(fx.world.agents[worker]["messages"])

    def request_rows(self, fx):
        return copy.deepcopy(fx.world.requests())

    def set_lead_goal(self, status, *, halted=False):
        root = lead_goal.folder(create=True)
        goal = dict(
            schema="kontor/lead-goal@1",
            id="synthetic-goal",
            owner=lead.LEAD,
            version=2,
            notices=0,
            status=status,
            name="Synthetic goal",
            result="The synthetic change works.",
            merge=False,
            release=False,
            limit=None,
            now="Synthetic state.",
            epic=None,
            suggested=None,
            halted=halted,
            button=None,
            history=[],
            audits=[],
            mark=None,
            runs=0,
        )
        lead_goal._write(root / (lead.LEAD + ".json"), goal)

    def test_accepted_order_restores_parent_link_without_sending_and_twice_is_safe(self):
        worker = self.accepted(self.fx, "build-running")
        self.world.drop_parent_labels(worker)
        before_state = self.fx.state("build-running")
        before_requests = self.requests(self.fx)
        before_messages = self.messages(self.fx, worker)
        result = self.observe(self.fx, "build-running")
        self.assertEqual(result["status"], "accepted")
        labels = self.world.agents[worker]["labels"]
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(self.world.update_calls[0]["labels"]["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.requests(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.fx.state("build-running"), before_state)
        # The same check a second time changes nothing and sends nothing.
        again = self.observe(self.fx, "build-running")
        self.assertEqual(again["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(self.requests(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.world.agents[worker]["labels"], labels)

    def test_finished_worker_correction_restores_then_sends_to_same_worker(self):
        worker = self.fx.prepare_build("build-1")
        self.world.drop_parent_labels(worker)
        before_messages = self.messages(self.fx, worker)
        self.fx.define_goal("fix-1", "DEV", lead.BINDING_BUILD, lead.FIX_BRIEF)
        self.assertEqual(self.fx.deliver("fix-1")["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 1)
        labels = self.world.agents[worker]["labels"]
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)
        state = self.fx.state("fix-1")
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(
            state["attempts"][-1]["correction"]["labels"]["paseo.parent-agent-id"],
            lead.LEAD,
        )
        messages = self.messages(self.fx, worker)
        self.assertEqual(
            [m["kind"] for m in messages],
            [m["kind"] for m in before_messages] + ["ready", "order"],
        )
        self.assertEqual(set(self.world.agents), {worker})

    def test_settled_order_without_watch_row_restores_parent_link_for_correction(self):
        worker = self.fx.prepare_build("build-1")
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM supervised WHERE goal=?", ("build-1",))
            self.assertIsNone(
                db.execute(
                    "SELECT 1 FROM supervised WHERE goal=?", ("build-1",)
                ).fetchone()
            )
        self.world.drop_parent_labels(worker)
        before_messages = self.messages(self.fx, worker)
        self.fx.define_goal("fix-1", "DEV", lead.BINDING_BUILD, lead.FIX_BRIEF)
        self.assertEqual(self.fx.deliver("fix-1")["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 1)
        labels = self.world.agents[worker]["labels"]
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)
        self.assertEqual(
            self.fx.state("fix-1")["attempts"][-1]["agent_id"], worker
        )
        messages = self.messages(self.fx, worker)
        self.assertEqual(
            [m["kind"] for m in messages],
            [m["kind"] for m in before_messages] + ["ready", "order"],
        )
        self.assertEqual(set(self.world.agents), {worker})

    # The closed-reply reader still requires its registered committed-turn proof
    # in this fixture; link restoration and the ordinary answer flow stay separate.
    def test_settled_reused_seat_restores_owner_from_recorded_labels(self):
        worker = self.fx.prepare_build("build-1")
        state = self.fx.state("build-1")
        attempt = state["attempts"][-1]
        recorded = copy.deepcopy(self.world.agents[worker]["labels"])
        attempt.pop("parent_input", None)
        attempt["reuse"] = {"labels": recorded}
        with d.guidance._history(self.project) as db:
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state, sort_keys=True), "build-1"),
            )
            db.execute("DELETE FROM supervised WHERE goal=?", ("build-1",))
        self.world.drop_parent_labels(worker)
        result = d._restore_parent_link(
            self.project,
            goal="build-1",
            state=state,
            worker=worker,
            owner=lead.LEAD,
        )
        self.assertIsNotNone(result)
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(
            self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD
        )
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)

    def test_refuses_settled_order_without_recorded_or_body_owner(self):
        worker = self.fx.prepare_build("build-1")
        state = self.fx.state("build-1")
        attempt = state["attempts"][-1]
        attempt.pop("parent_input", None)
        with d.guidance._history(self.project) as db:
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state, sort_keys=True), "build-1"),
            )
            db.execute("DELETE FROM supervised WHERE goal=?", ("build-1",))
        self.world.drop_parent_labels(worker)
        result = d._restore_parent_link(
            self.project,
            goal="build-1",
            state=state,
            worker=worker,
            owner=lead.LEAD,
        )
        self.assertIsNone(result)
        self.assertEqual(self.world.update_calls, [])
        self.assertNotIn(
            "paseo.parent-agent-id", self.world.agents[worker]["labels"]
        )

    def test_closed_worker_ordinary_stopped_answer_is_read_recorded_and_corrected(self):
        worker = self.accepted(self.fx, "build-stopped")
        self.world.finish_turn(worker, "Stopped.")
        self.world.close_worker(worker)
        self.world.drop_parent_labels(worker)
        before_messages = self.messages(self.fx, worker)
        before_requests = self.requests(self.fx)
        observed = self.observe(self.fx, "build-stopped")
        self.assertIn(observed["status"], ("reply_observed", "history_unconfirmed"))
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(self.requests(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(
            self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD
        )
        # The lead records the outcome of the ordinary closed answer.
        state = self.fx.state("build-stopped")
        assignment_id = state["attempts"][-1]["assignment_id"]
        fields = dict(
            assignment_id=assignment_id,
            outcome="verified",
            executor=worker,
            verifier=str(uuid.uuid4()),
        )
        evidence = self.root / "stopped.evidence.json"
        evidence.write_text(json.dumps(dict(fields, evidence={"check": "stopped"})))
        result = self.root / "stopped.result.json"
        result.write_text(
            json.dumps(dict(fields, evidence_path=str(evidence)))
        )
        self.assertTrue(d.guidance.record(self.root, result)["recorded"])
        self.fx.define_goal("fix-stopped", "DEV", lead.BINDING_BUILD, lead.FIX_BRIEF)
        self.assertEqual(self.fx.deliver("fix-stopped")["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(self.fx.state("fix-stopped")["attempts"][-1]["agent_id"], worker)
        messages = self.messages(self.fx, worker)
        self.assertEqual([m["kind"] for m in messages][-2:], ["ready", "order"])
        self.assertEqual(self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD)

    def test_running_check_restores_parent_link_without_sending(self):
        self.fx.define_goal("check-1", "QA", lead.BINDING_CHECK, lead.CHECK_BRIEF)
        self.assertEqual(self.fx.deliver("check-1")["status"], "accepted")
        worker = self.fx.state("check-1")["attempts"][-1]["agent_id"]
        self.assertEqual(self.world.agents[worker]["status"], "running")
        self.world.drop_parent_labels(worker)
        before_state = self.fx.state("check-1")
        before_requests = self.request_rows(self.fx)
        before_messages = self.messages(self.fx, worker)
        result = self.observe(self.fx, "check-1")
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 1)
        labels = self.world.agents[worker]["labels"]
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)
        self.assertEqual(self.request_rows(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.fx.state("check-1"), before_state)

    def test_result_read_restores_parent_link_before_native_session_check(self):
        worker = self.accepted(self.fx, "build-result")
        self.world.drop_parent_labels(worker)
        state = self.fx.state("build-result")
        state["delivery"] = {"task": "SYN-2"}
        terms = {
            "project": self.project,
            "owner": lead.LEAD,
            "tasks": {"SYN-2": {"workspace_id": "w"}},
        }
        before_requests = self.request_rows(self.fx)
        before_messages = self.messages(self.fx, worker)
        seen = []
        real_native = d.continuation._native

        def native(attempt, operation):
            if operation.get("step") == "parent":
                return real_native(attempt, operation)
            seen.append(copy.deepcopy(self.world.agents[worker]["labels"]))
            return {
                "started": True,
                "inert": True,
                "status": "idle",
                "session": d.guidance._sha(state["recovery"]["session"]),
                "input": state["attempts"][-1]["accepted_id"],
                "workspace_id": "w",
                "provider": attempt["provider"],
                "model": attempt["model"],
                "mode": attempt["mode"],
                "effort": attempt["effort"],
            }

        with patch.object(d.continuation, "_native", native):
            team.idle(state, terms)
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(seen[0]["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(
            self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD
        )
        self.assertEqual(self.request_rows(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)

    def test_confirmation_read_restores_parent_link_without_sending(self):
        worker = self.accepted(self.fx, "build-confirmation")
        self.world.drop_parent_labels(worker)
        before_state = self.fx.state("build-confirmation")
        before_requests = self.request_rows(self.fx)
        before_messages = self.messages(self.fx, worker)
        binding = {
            "goal_id": "build-confirmation",
            "executor": worker,
            "owner": lead.LEAD,
            "cwd": str(self.fx.cwd),
        }
        confirmation._check_checkout(binding, project=self.project)
        self.assertEqual(len(self.world.update_calls), 1)
        labels = self.world.agents[worker]["labels"]
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)
        self.assertEqual(self.request_rows(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.fx.state("build-confirmation"), before_state)

    def test_paused_or_stopped_goal_still_holds_correction_and_needs_only_a_tap(self):
        for status, halted, reason in (
            ("paused", False, "goal_paused"),
            ("stopped", True, "goal_stopped"),
        ):
            with self.subTest(status=status):
                fx = self.fresh()
                world = fx.world
                worker = fx.prepare_build("build-1")
                self.set_lead_goal(status, halted=halted)
                world.drop_parent_labels(worker)
                before_requests = self.request_rows(fx)
                before_messages = self.messages(fx, worker)
                fx.define_goal("fix-1", "DEV", lead.BINDING_BUILD, lead.FIX_BRIEF)
                with self.assertRaises(ValueError) as caught:
                    fx.deliver("fix-1")
                self.assertEqual(
                    getattr(caught.exception, "fact", {}).get("reason"), reason
                )
                self.assertEqual(len(world.update_calls), 1)
                self.assertEqual(
                    world.agents[worker]["labels"]["paseo.parent-agent-id"],
                    lead.LEAD,
                )
                self.assertEqual(self.request_rows(fx), before_requests)
                self.assertEqual(self.messages(fx, worker), before_messages)
                self.assertEqual(set(world.agents), {worker})
                self.assertFalse(d._has_reservation(fx.project, "fix-1"))
                self.set_lead_goal("working", halted=False)
                self.assertEqual(fx.deliver("fix-1")["status"], "accepted")
                self.assertEqual(len(world.update_calls), 1)
                self.assertEqual(
                    fx.state("fix-1")["attempts"][-1]["agent_id"], worker
                )
                self.assertEqual(set(world.agents), {worker})
                messages = self.messages(fx, worker)
                self.assertEqual(
                    [m["kind"] for m in messages][-2:], ["ready", "order"]
                )

    def test_watcher_scan_restores_parent_link_without_sending(self):
        worker = self.accepted(self.fx, "build-watch")
        self.world.drop_parent_labels(worker)
        before_state = self.fx.state("build-watch")
        before_requests = self.requests(self.fx)
        before_messages = self.messages(self.fx, worker)
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: self.world.grant,
                watch_grant=lambda *_: self.world.grant,
            )
        self.assertEqual(results, [{"goal_id": "build-watch", "status": "accepted"}])
        self.assertEqual(len(self.world.update_calls), 1)
        labels = self.world.agents[worker]["labels"]
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD)
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)
        self.assertEqual(self.requests(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.fx.state("build-watch"), before_state)

    def test_watcher_refused_update_holds_one_order_and_scans_the_next(self):
        self.fx.define_goal("build-a", "DEV", lead.BINDING_BUILD, lead.BUILD_BRIEF)
        self.assertEqual(self.fx.deliver("build-a")["status"], "accepted")
        first = self.fx.state("build-a")["attempts"][-1]["agent_id"]
        self.world.close_worker(first)
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM slots WHERE goal=?", ("build-a",))
        self.fx.define_goal("check-b", "QA", lead.BINDING_CHECK, lead.CHECK_BRIEF)
        self.assertEqual(self.fx.deliver("check-b")["status"], "accepted")
        second = self.fx.state("check-b")["attempts"][-1]["agent_id"]
        self.assertNotEqual(first, second)
        self.world.drop_parent_labels(first)
        self.world.drop_parent_labels(second)
        self.world.refuse_update_ids = {first}
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: self.world.grant,
                watch_grant=lambda *_: self.world.grant,
            )
        self.assertEqual(
            {item["goal_id"]: item["status"] for item in results},
            {"build-a": "held", "check-b": "accepted"},
        )
        self.assertEqual(len(self.world.update_calls), 2)
        self.assertEqual(self.world.update_calls[0]["id"], first)
        self.assertEqual(self.world.update_calls[1]["id"], second)
        self.assertNotIn("paseo.parent-agent-id", self.world.agents[first]["labels"])
        self.assertEqual(
            self.world.agents[second]["labels"]["paseo.parent-agent-id"], lead.LEAD
        )

    def test_present_parent_link_reads_worker_only_and_no_session_list(self):
        worker = self.accepted(self.fx, "build-linked")
        before_state = self.fx.state("build-linked")
        before_lists = self.world.ls_calls
        before_requests = self.request_rows(self.fx)
        before_messages = self.messages(self.fx, worker)
        result = d._restore_parent_link(
            self.project,
            goal="build-linked",
            state=before_state,
            worker=worker,
            owner=lead.LEAD,
        )
        self.assertIsNone(result)
        self.assertEqual(self.world.ls_calls, before_lists)
        self.assertEqual(self.world.update_calls, [])
        self.world.ls_calls = 0
        self.assertEqual(self.observe(self.fx, "build-linked")["status"], "accepted")
        self.assertEqual(self.world.ls_calls, 1)
        self.assertEqual(self.world.update_calls, [])
        self.assertEqual(self.request_rows(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.fx.state("build-linked"), before_state)

    def test_missing_parent_link_reads_one_list_and_inspects_readback(self):
        worker = self.accepted(self.fx)
        state = self.fx.state("build-1")
        self.world.drop_parent_labels(worker)
        self.world.ls_calls = 0
        restored = d._restore_parent_link(
            self.project,
            goal="build-1",
            state=state,
            worker=worker,
            owner=lead.LEAD,
        )
        self.assertIsNotNone(restored)
        self.assertEqual(self.world.ls_calls, 1)
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertEqual(
            self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD
        )
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD)

    def test_refuses_another_parent_without_update(self):
        worker = self.accepted(self.fx)
        labels = self.world.agents[worker]["labels"]
        labels["paseo.parent-agent-id"] = lead.LEAD_OTHER
        self.world.agents[worker]["parentAgentId"] = lead.LEAD_OTHER
        self.world.write()
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])
        self.assertEqual(labels["paseo.parent-agent-id"], lead.LEAD_OTHER)

    def test_refuses_another_parent_even_when_both_labels_are_missing(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        self.world.agents[worker]["parentAgentId"] = lead.LEAD_OTHER
        self.world.write()
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])
        self.assertNotIn("paseo.parent-agent-id", self.world.agents[worker]["labels"])
        self.assertEqual(self.world.agents[worker]["parentAgentId"], lead.LEAD_OTHER)

    def test_refuses_partial_parent_label_mismatch_without_update(self):
        worker = self.accepted(self.fx)
        labels = self.world.agents[worker]["labels"]
        labels["paseo.parent-server-id"] = "another-server"
        labels.pop("paseo.parent-agent-id", None)
        self.world.agents[worker]["parentAgentId"] = None
        self.world.write()
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])
        self.assertEqual(labels["paseo.parent-server-id"], "another-server")
        self.assertNotIn("paseo.parent-agent-id", labels)

    def test_refuses_archived_worker_without_update(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        self.world.archive_worker(worker)
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])
        self.assertNotIn("paseo.parent-agent-id", self.world.agents[worker]["labels"])

    def test_refuses_deleted_worker_without_update(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        self.world.delete_worker(worker)
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])

    def test_refuses_changed_lead_session_without_update(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        parent = self.world.parents[lead.LEAD]
        parent["persistence"]["sessionId"] = "another-session"
        parent["runtimeInfo"]["sessionId"] = "another-session"
        self.world.write()
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])
        self.assertNotIn("paseo.parent-agent-id", self.world.agents[worker]["labels"])

    def test_worker_differences_are_refused_after_restore_without_sending(self):
        cases = [
            ("title", lambda agent: agent.__setitem__("title", "DEV • SYN-2 • Changed title")),
            ("folder", lambda agent: agent.__setitem__("cwd", str(self.root / "other-folder"))),
            ("workspace", lambda agent: agent.__setitem__("workspaceId", "other-workspace")),
            ("model", lambda agent: agent.__setitem__("model", "model-other")),
            ("permission", lambda agent: agent.__setitem__("pendingPermissions", [dict(id="p", tool="bash")])),
        ]
        for name, change in cases:
            with self.subTest(case=name):
                fx = self.fresh()
                worker = self.accepted(fx)
                labels = copy.deepcopy(fx.world.agents[worker]["labels"])
                state = fx.state("build-1")
                attempt = copy.deepcopy(state["attempts"][-1])
                attempt["correction"] = {
                    "labels": labels,
                    "title": d._sha(fx.world.agents[worker]["title"]),
                }
                place = {
                    "project_id": "p",
                    "workspace_id": "w",
                    "task": "SYN-2",
                    "cwd": str(fx.cwd),
                }
                fx.world.drop_parent_labels(worker)
                change(fx.world.agents[worker])
                fx.world.write()
                before_requests = self.request_rows(fx)
                before_messages = self.messages(fx, worker)
                with self.assertRaises(ValueError):
                    d._explicit_worker_check(
                        place,
                        attempt,
                        lead.LEAD,
                        project=fx.project,
                        order_goal="build-1",
                    )
                self.assertEqual(len(fx.world.update_calls), 1)
                self.assertEqual(
                    fx.world.agents[worker]["labels"]["paseo.parent-agent-id"],
                    lead.LEAD,
                )
                self.assertEqual(self.request_rows(fx), before_requests)
                self.assertEqual(self.messages(fx, worker), before_messages)

    def test_refuses_another_caller_without_update(self):
        worker = self.accepted(self.fx)
        state = self.fx.state("build-1")
        self.world.drop_parent_labels(worker)
        with patch.dict(os.environ, {"PASEO_AGENT_ID": lead.LEAD_OTHER}, clear=False):
            self.assertIsNone(
                d._restore_parent_link(
                    self.project,
                    goal="build-1",
                    state=state,
                    worker=worker,
                    owner=lead.LEAD,
                )
            )
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            self.assertIsNone(
                d._restore_parent_link(
                    self.project,
                    goal="build-1",
                    state=state,
                    worker=worker,
                    owner=lead.LEAD,
                )
            )
        self.assertEqual(self.world.update_calls, [])
        self.assertNotIn(
            "paseo.parent-agent-id", self.world.agents[worker]["labels"]
        )

    def test_refuses_original_label_difference_without_update(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        self.world.agents[worker]["labels"]["task"] = "SYN-OTHER"
        self.world.write()
        with self.assertRaises(ValueError):
            self.observe(self.fx, "build-1")
        self.assertEqual(self.world.update_calls, [])
        self.assertNotIn(
            "paseo.parent-agent-id", self.world.agents[worker]["labels"]
        )

    def test_refused_update_is_plain_repeatable_and_sends_nothing(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        self.world.refuse_update = True
        before_state = self.fx.state("build-1")
        before_requests = self.requests(self.fx)
        before_messages = self.messages(self.fx, worker)
        with self.assertRaises(d.DispatchError) as caught:
            self.observe(self.fx, "build-1")
        text = str(caught.exception)
        self.assertIn(worker, text)
        self.assertIn("nothing was sent", text)
        self.assertIn("Run the same command again", text)
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertNotIn("paseo.parent-agent-id", self.world.agents[worker]["labels"])
        self.assertEqual(self.requests(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.assertEqual(self.fx.state("build-1"), before_state)
        self.world.refuse_update = False
        self.assertEqual(self.observe(self.fx, "build-1")["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 2)
        self.assertEqual(self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD)

    def test_readback_mismatch_is_plain_repeatable_and_sends_nothing(self):
        worker = self.accepted(self.fx)
        self.world.drop_parent_labels(worker)
        self.world.update_noop = True
        before_requests = self.requests(self.fx)
        before_messages = self.messages(self.fx, worker)
        with self.assertRaises(d.DispatchError) as caught:
            self.observe(self.fx, "build-1")
        text = str(caught.exception)
        self.assertIn(worker, text)
        self.assertIn("nothing was sent", text)
        self.assertIn("Run the same command again", text)
        self.assertEqual(len(self.world.update_calls), 1)
        self.assertNotIn("paseo.parent-agent-id", self.world.agents[worker]["labels"])
        self.assertEqual(self.requests(self.fx), before_requests)
        self.assertEqual(self.messages(self.fx, worker), before_messages)
        self.world.update_noop = False
        self.assertEqual(self.observe(self.fx, "build-1")["status"], "accepted")
        self.assertEqual(len(self.world.update_calls), 2)
        self.assertEqual(self.world.agents[worker]["labels"]["paseo.parent-agent-id"], lead.LEAD)


if __name__ == "__main__":
    unittest.main()

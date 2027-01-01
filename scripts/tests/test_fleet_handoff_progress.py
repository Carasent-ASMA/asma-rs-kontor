"""Direct handoff regressions. The host is synthetic. The supervisor starts cold."""
import json
import os
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

import test_fleet_lead_goal as goals
import test_fleet_lead_corrections as host
import kontor_fleet
from kontor_fleet import delegation, delivery, dispatch, lead_goal, quality, watcher


DEFECT = "READING VALUE PRODUCED 0. EXPECTED 1. SET VALUE TO 1."


def _snapshot(world):
    return {key: val for key, val in vars(world).items()
            if key not in ("real_run", "test", "cli", "cwd", "root", "paseo")}


def _restore(world, saved):
    saved["refuse_update_ids"] = set(saved["refuse_update_ids"])
    vars(world).update(saved)


def cold_tick():
    # Only the fake external service survives the process boundary.
    data = json.load(sys.stdin)
    world = host.World(unittest.TestCase(), *map(Path, data["paths"]))
    _restore(world, data["host"])
    if getattr(world, "sibling", None):
        from test_fleet_delivery_overlap import with_sibling
        world.paseo = with_sibling(world)
    world.write()
    standing = watcher.Standing(world.root, "a"*64, "b"*64)
    (world.root / watcher._AMENDMENT).touch()
    driver = watcher.Watcher(None, lambda: standing)
    with (patch.object(subprocess, "run", world.run_cli),
          patch.object(watcher.Watcher, "_selected", return_value=world.root),
          patch.object(watcher.Watcher, "_source", return_value={}),
          patch.object(watcher.Watcher, "read_grant", return_value=({"project": data["project"]}, world.grant)),
          patch.object(watcher.Watcher, "registration", side_effect=lambda *a, **kw: world.grant),
          patch.object(watcher, "check_handoff", return_value=None),
          patch.object(delivery, "now", return_value=data["now"]),
          patch.object(dispatch.follow, "subscribe", return_value=True),
          patch.object(dispatch.reply, "wait", return_value=None)):
        if getattr(world, "observe_review", False):
            # The disposable host substitutes the listener process boundary.
            # Capture the original reservation before native delivery.
            def start(project, goal, state, labels):
                world.observer = json.loads(json.dumps([goal, state, labels]))

            with (patch.object(dispatch.review_witness, "configured", return_value=True),
                  patch.object(dispatch.review_witness, "start", start)):
                rows = driver.tick()
        elif getattr(world, "withdraw_on_send", False):
            send = dispatch.reply.send

            def withdraw(*args, **kwargs):
                world.withdraw_on_send = False
                world.grant = None
                return send(*args, **kwargs)

            with patch.object(dispatch.reply, "send", withdraw):
                rows = driver.tick()
        elif getattr(world, "crash_after_ready", False):
            send = dispatch._send_ready

            def interrupted(*args, **kwargs):
                send(*args, **kwargs)
                world.crash_after_ready = False
                raise OSError("synthetic process stopped after native readiness")

            with patch.object(dispatch, "_send_ready", interrupted):
                rows = driver.tick()
        else:
            rows = driver.tick()
        world.process_requests()
    print(json.dumps(dict(rows=rows, host=_snapshot(world),
                          reader=kontor_fleet.__file__), default=list))


def roster(kind):
    def prepare(test):
        test.roster = kind
        return test
    return prepare


class HandoffProgress(unittest.TestCase):
    def setUp(self):
        mode = getattr(getattr(self, self._testMethodName), "roster", "standard")
        if mode == "sibling":
            from test_fleet_delivery_overlap import DeliveryOverlap
            self.overlap = DeliveryOverlap()
            self.addCleanup(self.overlap.doCleanups)
            self.overlap.setUp()
            self.g = g = self.overlap.g
        else:
            self.g = g = goals.LeadGoal()
            self.addCleanup(g.doCleanups)
            g.setUp()
        self.h, self.case, self.s = g.h, g.case, g.suite
        self.w = g.h.world
        if mode == "transfer":
            from test_fleet_team_descriptions import add_team, review, yaml
            add_team(g, audit=True)
            file = self.h.config / "fleet.yml"
            data = yaml.safe_load(file.read_text())
            del data["bindings"][review.AUD]
            file.write_text(yaml.safe_dump(data))
        if mode == "developer":
            self.case.job = self.h.write_assignment(self.case.root, "DEV", "implementation", "consequential",
                                                    "DEV • SYN-2 • Correct the value")
            self.case.place = self.h.write_placement(self.case.root, commit=self.h.original_commit,
                                                     bundle=None, digest=None, expires=self.case.hard)
            g.order["tasks"]["SYN-2"].update(binding=host.BINDING_BUILD, role="DEV")
        if mode != "sibling":
            g.begin()
            order = dict(g.order, required_audits=["SYN-2"]) if mode == "audit" else None
            plan = g.plan(order)
            self.assertEqual(plan["status"], "active")
            self.mandate = plan["delivery_id"]
        self.w.parents = {g.lead: self.w.parents[g.lead]}
        self.w.write()

    def orders(self, worker):
        return [m for m in self.w.agents[worker]["messages"] if m["kind"] == "order"]

    def history(self):
        with delivery._snapshot(self.h.project) as db:
            if not db:
                return {}
            tables = {name for name, in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            result = {}
            for name in ("supervised", "delivery_spend", "results", "reassessments", "dispatch"):
                result[name] = db.execute("SELECT count(*) FROM " + name).fetchone()[0] if name in tables else 0
            return result

    def restart(self):
        # Restore no Python scheduler objects, only the fake provider's native state.
        paths = [str(p) for p in (self.w.root, self.w.cli, self.w.cwd)]
        imports = [str(Path(kontor_fleet.__file__).resolve().parent.parent),
                   str(Path(goals.__file__).resolve().parent),
                   str(Path(__file__).resolve().parent)]
        code = ("import sys; sys.path[:0] = " + repr(imports) +
                "; import kontor_fleet; import test_fleet_handoff_progress as t; t.cold_tick()")
        env = dict(os.environ)
        env.pop("PASEO_AGENT_ID", None)
        raw = self.w.real_run([sys.executable, "-IB", "-c", code], env=env, check=True,
                              timeout=90, stdout=subprocess.PIPE, text=True,
                              input=json.dumps(dict(paths=paths, now=self.case.now, project=self.h.project,
                                                    host=_snapshot(self.w)), default=list))
        data = json.loads(raw.stdout)
        self.assertEqual(data["reader"], kontor_fleet.__file__)
        _restore(self.w, data["host"])
        print("restart", data["rows"], self.history(), "pending", watcher.pending(self.h.project))
        return data["rows"]

    def reject(self, *, record=True, start=True, transfer=False):
        if start:
            self.case.start()
        self.s.settle(self.case.root, 0)
        self.assertEqual((self.h.cwd / "value").read_text(), "0")
        if transfer:
            previous = self.h.state(self.case.root)["attempts"][-1]["assignment_id"]
            move = dict(assignment=previous, writer_receipt=str(self.s.receipt),
                        reason="The change now affects permissions.")
            task = dict(self.g.order["tasks"]["SYN-2"], binding="team/north/implement")
            proposal = dict(self.g.order, tasks={"SYN-2": task}, required_audits=["SYN-2"],
                            audit_transfers={"SYN-2": move})
            answer = self.g.plan(proposal)
            self.assertEqual(answer.get("delivery_id"), self.mandate, answer)
        proposal = self.s.propose("QA")
        job, place = self.s.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        binding = proposal["binding"]
        self.assertEqual(self.h.deliver(job, place, binding=binding,
                                        excluded=("red",))["status"], "accepted")
        reviewer = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.assertNotEqual(self.case.worker, reviewer)
        self.w.process_requests()
        self.w.parents[self.g.lead].update(status="running")
        self.w.lose_order_ack = True
        self.w.write()
        answer = DEFECT + "\nREJECT"
        self.s.terminal(job, place, binding, answer)
        if not record:
            self.w.close_worker(reviewer)
            self.w.write()
            return
        with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
            result, digest = self.h.record(goal, outcome="verified", executor=reviewer,
                                           evidence=dict(revision=self.s.commit, role="QA",
                                                         answer=answer, verdict="reject", order=goal))
        self.assertTrue(result["recorded"])
        self.w.close_worker(reviewer)
        self.w.write()
        measure, = quality.report(self.h.project)["tasks"]
        self.assertEqual((measure["firstPass"], measure["rounds"]), (False, 1))
        print("verified QA rejection", self.s.commit, self.history())
        return reviewer, digest

    def expect_correction(self, *, record=True):
        self.restart()
        self.w.lose_order_ack = False
        self.restart()
        self.assertEqual(self.w.parents[self.g.lead]["status"], "running")
        orders = self.orders(self.case.worker)
        self.assertEqual(len(orders), 2, "No single accepted correction after a verified QA rejection")
        self.assertIn(DEFECT, orders[-1]["text"])
        self.assertEqual(self.case.charges(), 3)
        self.assertEqual(self.history()["reassessments"], 1)
        self.assertNotEqual(self.g.goal()["status"], "done")
        correction, = self.placed("SWE", self.s.commit)
        self.correct_value(correction, 1, record=record)
        self.expect_recheck()

    def test_sealed_rejection_needs_no_manual_verifier(self):
        self.reject(record=False)
        self.expect_correction(record=False)
        self.assertEqual(self.history()["results"], 2)

    def test_verified_qa_reject_reaches_writer_while_lead_busy(self):
        self.reject()
        self.expect_correction()

    def test_adverse_reassessment_routes_correction_while_lead_busy(self):
        reviewer, digest = self.reject()
        with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
            self.s.reassess(reviewer, digest)
        self.expect_correction()

    def before_watch(self):
        self.w.grant = None
        try:
            self.case.deliver()
        except dispatch.DispatchError as exc:
            self.assertIn("watcher grant", str(exc))
            print("before watch", exc, self.history())
        self.assertFalse(self.w.agents)
        self.assertEqual(self.history().get("delivery_spend", 0), 0)
        self.w.grant = goals.GRANT

    def expect_start(self):
        self.restart()
        self.restart()
        self.assertEqual(len(self.w.agents), 1, "Original task stranded after capability returned")
        worker, = self.w.agents
        self.assertEqual(len(self.orders(worker)), 1)
        self.assertEqual(self.h.state(self.case.root)["phase"], "accepted")
        self.assertEqual(self.case.charges(), 1)

    def test_grant_restored_before_watch(self):
        self.before_watch()
        self.expect_start()

    def test_different_generation_never_overrides_pinned_grant(self):
        self.before_watch()
        self.w.grant = "d" * 64
        self.restart()
        self.assertFalse(self.w.agents)
        self.assertTrue(watcher.pending(self.h.project))
        self.w.grant = goals.GRANT
        self.expect_start()

    def test_pause_after_grant_restored_still_blocks_effects(self):
        self.before_watch()
        self.g.tap("pause")
        self.restart()
        self.assertFalse(self.w.agents)
        self.assertEqual(self.history().get("delivery_spend", 0), 0)

    def test_clean_checkout_resumes_after_restart(self):
        path = self.h.cwd / "base.txt"
        original = path.read_bytes()
        path.write_text("Other work in progress")
        try:
            self.case.deliver()
        except dispatch.DispatchError as exc:
            self.assertIn("Checkout changed", str(exc))
            print("before watch", exc, self.history())
        self.restart()
        self.assertEqual(path.read_text(), "Other work in progress")
        self.assertFalse(self.w.agents)
        self.assertEqual(self.history().get("delivery_spend", 0), 0)
        path.write_bytes(original)
        self.expect_start()

    def test_explicit_resubmission_control_does_not_duplicate(self):
        self.before_watch()
        self.case.start()
        self.assertEqual(self.case.deliver()["status"], "accepted")
        self.expect_start()

    def test_qa_pass_never_generates_correction(self):
        self.case.start()
        self.s.settle(self.case.root, 0)
        self.g.checked("QA", "pass")
        self.restart()
        self.restart()
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.assertEqual(self.history()["reassessments"], 0)
        self.assertNotEqual(self.g.goal()["status"], "done")

    def test_question_about_filing_allows_implementation(self):
        question = "Should I file a separate issue for the lost proof and refused lookup?"
        report = lead_goal.submit("say", dict(kind="needs", text=question))
        self.assertEqual(report["status"], "needs")
        self.case.start()
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.assertEqual(self.g.goal()["now"], question)

    def test_accepted_input_recovers_after_lost_ack_and_lease_expiry(self):
        self.w.lose_order_ack = True
        receipt = self.case.deliver()
        self.w.process_requests()
        self.assertIn(receipt["status"], ("accepted", "uncertain", "history_unconfirmed"))
        worker, = self.w.agents
        self.assertEqual(len(self.orders(worker)), 1)
        observed = self.orders(worker)[0]["message_id"]
        initial = self.h.state(self.case.root)
        self.w.lose_order_ack = False
        self.case.now = initial["delivery"]["lease_until"] + 1
        self.expect_start()
        final = self.h.state(self.case.root)
        self.assertEqual(final["attempts"][-1]["accepted_id"], observed)
        self.assertEqual(final["delivery"]["effect"], initial["delivery"]["effect"])
        self.assertEqual(final["delivery"]["ceiling"], initial["delivery"]["ceiling"])

    def correct_value(self, goal, number, *, record=True):
        state = self.h.state(goal)
        attempt = state["attempts"][-1]
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(attempt["agent_id"], self.case.worker)
        self.assertEqual(number, 1)
        fixed = self.h.commit_file("value", "1")
        self.assertNotEqual(fixed, self.s.commit)
        digest = state["correction_proof"]["lineage"][-1][2]
        proof = dict(scope=[attempt["assignment_id"], digest, fixed],
                     examples="synthetic", reproduction="Read value", cause="Wrong literal",
                     related="File exists", test="Read value and compare to 1", before="0", after="1")
        self.h.finish(self.case.worker, "Correction proof: " + json.dumps(proof))
        if record:
            self.h.record(goal, outcome="verified", executor=self.case.worker,
                          evidence={"revision": fixed})
        self.w.close_worker(self.case.worker)
        self.w.write()
        self.s.receipt = self.h.root / (goal + ".evidence.json")
        self.s.writer = goal
        self.s.commit = fixed

    def manual_correction(self):
        reviewer, digest = self.reject()
        self.w.lose_order_ack = False
        plan = dict(reproduce="Read value", cause="Wrong literal", related="File exists",
                    test="Read value and compare to 1")
        with patch.object(self.s, "settle", self.correct_value):
            self.s.correct(reviewer, digest, DEFECT + "\nCorrection plan: " + json.dumps(plan))
        self.assertEqual((self.h.cwd / "value").read_text(), "1")
        self.assertEqual(len(self.orders(self.case.worker)), 2)
        print("explicit correction", self.s.commit, self.history())

    def test_explicit_correction_and_independent_recheck_control(self):
        self.manual_correction()
        passed = self.g.checked("QA", report=self.verify_value)
        self.assertEqual(json.loads(passed.read_text())["evidence"]["revision"], self.s.commit)
        self.assertEqual(self.case.charges(), 4)
        self.assertEqual(self.history()["reassessments"], 1)

    def placed(self, role, revision):
        with delivery._snapshot(self.h.project) as db:
            for goal, body in db.execute("SELECT goal,body FROM dispatch"):
                state = json.loads(body)
                if state["phase"] != "accepted":
                    continue
                attempt = state["attempts"][-1]
                if attempt["work_key"] == [role, "SYN-2"] and attempt["placement_commit"] == revision:
                    yield goal

    def accept(self, worker, goal):
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            return delegation.accept(self.h.root, goal, self.g.watch)

    def expect_recheck(self):
        self.restart()
        self.restart()
        self.assertEqual(self.w.parents[self.g.lead]["status"], "running")
        checks = list(self.placed("QA", self.s.commit))
        self.assertEqual(len(checks), 1, "No independent QA recheck of the corrected revision")
        goal, = checks
        reviewer = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.assertNotIn(reviewer, (self.case.worker, self.g.lead))
        binding = self.accept(reviewer, goal)
        self.assertEqual((binding["role"], binding["revision"]), ("QA", self.s.commit))
        self.assertEqual(self.case.charges(), 4)
        self.assertEqual(self.history()["reassessments"], 1)
        self.assertEqual((self.h.cwd / "value").read_text(), "1")
        self.assertNotEqual(self.g.goal()["status"], "done")

    def test_accepted_correction_returns_to_independent_qa(self):
        self.manual_correction()
        self.expect_recheck()

    def test_expired_lease_reconciles_original_worker_intake(self):
        initial = self.case.start()
        self.assertEqual(self.accept(self.case.worker, self.case.root)["role"], "SWE")
        self.case.now = initial["delivery"]["lease_until"] + 1
        self.expect_start()
        binding = self.accept(self.case.worker, self.case.root)
        self.assertEqual(binding["assignment_id"], initial["attempts"][-1]["assignment_id"])
        self.assertGreater(binding["lease_until"], self.case.now)
        self.assertEqual(binding["deadline"], initial["delivery"]["ceiling"])

    def test_last_run_cannot_fund_both_repair_and_recheck(self):
        self.g.tap("save", draft=dict(goals.DRAFT, limit=dict(runs=3)))
        self.reject()
        rows = self.restart()
        self.assertIn("review_budget", [row.get("reason") for row in rows])
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.assertTrue(watcher.pending(self.h.project))

    def test_changed_rejection_bytes_never_reach_writer(self):
        self.reject()
        with delivery._snapshot(self.h.project) as db:
            location, = db.execute("SELECT evidence FROM delivery_receipts WHERE action='correct'").fetchone()
        path = Path(location)
        original = path.read_bytes()
        path.write_bytes(original + b" ")
        self.restart()
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.assertTrue(watcher.pending(self.h.project))
        path.write_bytes(original)
        self.restart()
        self.assertEqual(len(self.orders(self.case.worker)), 2)

    def test_changed_job_cannot_become_an_implicit_new_order(self):
        self.before_watch()
        self.case.job.write_bytes(self.case.job.read_bytes() + b" ")
        self.restart()
        self.assertFalse(self.w.agents)
        self.assertEqual(self.history()["delivery_spend"], 0)

    def test_hard_limit_still_blocks_stale_lease(self):
        initial = self.case.start()
        self.case.now = delivery._utc(initial["delivery"]["ceiling"])
        self.restart()
        with self.assertRaises(ValueError):
            self.accept(self.case.worker, self.case.root)
        self.assertEqual(initial["delivery"], self.h.state(self.case.root)["delivery"])
        self.assertEqual(self.case.charges(), 1)

    def test_generation_changes_require_published_renewal(self):
        self.before_watch()
        self.w.grant = "d" * 64
        self.restart()
        self.assertFalse(self.w.agents)
        self.g.watch.registration.return_value = self.w.grant
        self.g.watch.read_grant.return_value = ({}, self.w.grant)
        renewed = self.g.plan()
        self.assertEqual(renewed["status"], "active", renewed)
        self.expect_start()

    def test_restored_writer_can_receive_correction(self):
        self.before_watch()
        self.expect_start()
        self.case.worker, = self.w.agents
        self.reject(start=False)
        self.expect_correction()

    def test_reconcile_correction_after_interrupted_readiness(self):
        self.reject()
        self.w.crash_after_ready = True
        self.restart()
        self.assertFalse(self.w.crash_after_ready)
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.expect_correction()

    @roster("transfer")
    def test_transferred_team_owns_correction(self):
        self.reject(transfer=True)
        self.expect_correction()
        with delivery._snapshot(self.h.project) as db:
            rows = db.execute("SELECT json_extract(request,'$.binding') FROM delivery_receipts ORDER BY rowid")
            self.assertEqual([name for name, in rows][-2:], ["team/north/check", "team/north/implement"])

    @roster("audit")
    def test_required_audit_follows_qa(self):
        self.case.start()
        self.s.settle(self.case.root, 0)
        self.g.checked("QA")
        self.restart()
        self.restart()
        audit, = self.placed("AUD", self.s.commit)
        reviewer = self.h.state(audit)["attempts"][-1]["agent_id"]
        self.assertNotEqual(self.case.worker, reviewer)
        self.assertEqual(self.accept(reviewer, audit)["role"], "AUD")
        self.assertEqual(self.case.charges(), 3)

    def test_authorized_replacement_under_original_mandate(self):
        self.reject()
        prior = self.case.worker
        self.w.archive_worker(prior)
        self.w.write()
        self.restart()
        self.w.lose_order_ack = False
        self.restart()
        self.assertEqual(len(self.orders(prior)), 1)
        correction, = self.placed("SWE", self.s.commit)
        worker = self.h.state(correction)["attempts"][-1]["agent_id"]
        self.assertNotEqual(worker, prior)
        self.assertEqual(self.accept(worker, correction)["role"], "SWE")
        self.assertIn(DEFECT, self.orders(worker)[0]["text"])
        self.case.worker = worker
        self.correct_value(correction, 1)
        self.expect_recheck()

    def test_original_qa_intake_recovers_during_review(self):
        self.case.start()
        self.s.settle(self.case.root, 0)
        self.restart()
        goal, = self.placed("QA", self.s.commit)
        initial = self.h.state(goal)
        worker = initial["attempts"][-1]["agent_id"]
        self.assertEqual(self.accept(worker, goal)["role"], "QA")
        self.case.now = initial["delivery"]["lease_until"] + 1
        self.restart()
        updated = self.accept(worker, goal)
        self.assertEqual(updated["deadline"], initial["delivery"]["ceiling"])
        self.assertGreater(updated["lease_until"], self.case.now)
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(self.history()["results"], 1)
        self.assertEqual(len(self.orders(worker)), 1)

    @roster("developer")
    def test_selected_developer_uses_same_handoff(self):
        result = self.h.deliver(self.case.job, self.case.place, binding=host.BINDING_BUILD)
        self.assertEqual(result["status"], "accepted")
        self.case.worker, = self.w.agents
        self.w.process_requests()
        self.reject(start=False)
        self.restart()
        self.w.lose_order_ack = False
        self.restart()
        correction, = self.placed("DEV", self.s.commit)
        self.assertEqual(self.accept(self.case.worker, correction)["role"], "DEV")
        self.correct_value(correction, 1)
        self.expect_recheck()

    def test_second_rejection_requires_scope_specific_strategy(self):
        self.manual_correction()
        self.g.checked("QA", "reject")
        for _ in range(2):
            rows = self.restart()
            wait, = [r for r in rows if r.get("reason") == "strategy_required"]
            self.assertEqual((wait["task"], wait["owner"]), ("SYN-2", self.g.lead))
            self.assertEqual(self.case.charges(), 4)
            self.assertEqual(len(self.orders(self.case.worker)), 2)

    @roster("sibling")
    def test_busy_lead_rejection_and_independent_sibling_check(self):
        self.overlap.start("SYN-2")
        builder = self.overlap.start("SYN-3")
        self.reject(start=False, record=False)
        self.restart()
        self.w.lose_order_ack = False
        self.assertEqual(len(self.orders(self.case.worker)), 2)
        self.assertEqual(len(self.orders(builder)), 1)
        self.assertEqual(self.w.agents[builder]["status"], "running")
        root = self.overlap.other
        (root / "independent").write_text("done")
        self.h.git_at(root, "add", "independent")
        self.h.git_at(root, "commit", "-qm", "Independent result")
        revision = self.h.git_at(root, "rev-parse", "HEAD")
        self.h.finish(builder, "Independent result ready.")
        self.h.record("second", outcome="verified", executor=builder, evidence=dict(revision=revision))
        self.w.close_worker(builder)
        self.w.write()
        self.restart()
        self.restart()
        with delivery._snapshot(self.h.project) as db:
            goal, = db.execute("""SELECT goal FROM dispatch
                WHERE json_extract(body,'$.delivery.task')='SYN-3'
                AND json_extract(body,'$.delivery.review.role')='QA'""").fetchone()
        reviewer = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.assertEqual(self.accept(reviewer, goal)["revision"], revision)
        self.assertEqual(self.case.charges(), 5)
        self.assertEqual(self.w.agents[self.case.worker]["status"], "running")

    def test_renewed_approval_uses_settled_history_for_new_correction(self):
        self.reject()
        self.w.grant = "d" * 64
        self.restart()
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.assertEqual(self.history()["reassessments"], 0)
        self.g.watch.registration.return_value = self.w.grant
        self.g.watch.read_grant.return_value = ({}, self.w.grant)
        self.assertEqual(self.g.plan()["status"], "active")
        self.expect_correction()

    def test_revocation_before_release_preserves_unissued_reservation(self):
        self.before_watch()
        self.w.withdraw_on_send = True
        rows = self.restart()
        self.assertIn("watch_changed", [row.get("reason") for row in rows])
        self.assertFalse(self.w.withdraw_on_send)
        worker, = self.w.agents
        self.assertEqual(self.orders(worker), [])
        self.assertEqual(self.case.charges(), 1)
        state = self.h.state(self.case.root)
        self.assertEqual(state["phase"], "placing")
        self.assertIn("unissued", state["attempts"][-1])
        self.w.grant = goals.GRANT
        self.expect_start()
        final = self.h.state(self.case.root)
        self.assertEqual(state["delivery"]["effect"], final["delivery"]["effect"])
        self.assertEqual(state["attempts"][-1]["nonce"], final["attempts"][-1]["nonce"])

    def test_duplicate_native_supervisor_input_never_grants_intake(self):
        self.before_watch()
        self.expect_start()
        worker, = self.w.agents
        self.assertEqual(self.accept(worker, self.case.root)["role"], "SWE")
        seat = self.w.agents[worker]
        accepted = self.h.state(self.case.root)["attempts"][-1]["accepted_id"]
        item, = (row["item"] for row in seat["entries"] if row["item"].get("messageId") == accepted)
        self.w.add_entry(seat, item, seat["current_turn"])
        self.w.write()
        with self.assertRaises(ValueError):
            self.accept(worker, self.case.root)
        self.assertEqual(self.case.charges(), 1)

    def test_busy_writer_cannot_be_replaced_while_owning_checkout(self):
        self.reject()
        self.w.agents[self.case.worker].update(status="running")
        self.w.write()
        self.restart()
        self.assertEqual(self.case.charges(), 2)
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        self.w.close_worker(self.case.worker)
        self.w.write()
        self.expect_correction()

    def test_concurrent_specialist_findings_reach_one_correction_and_recheck(self):
        self.reject()
        self.w.lose_order_ack = False
        proposal = self.s.propose("AUD")
        job, place = self.s.files(proposal)
        binding = proposal["binding"]
        audit = proposal["assignment"]["goal_id"]
        self.assertEqual(self.h.deliver(job, place, binding=binding, excluded=("red",))["status"], "accepted")
        self.w.process_requests()
        auditor = self.h.state(audit)["attempts"][-1]["agent_id"]
        self.restart()
        self.assertEqual(self.case.charges(), 3)
        self.assertEqual(len(self.orders(self.case.worker)), 1)
        defect = "VERIFY EMPTY INPUT AS WELL."
        answer = defect + "\nREJECT"
        self.s.terminal(job, place, binding, answer)
        with patch.dict(os.environ, PASEO_AGENT_ID=auditor):
            self.h.record(audit, outcome="verified", executor=auditor,
                          evidence=dict(revision=self.s.commit, role="AUD", answer=answer, verdict="reject", order=audit))
        self.w.close_worker(auditor)
        self.w.write()
        self.restart()
        self.restart()
        self.assertEqual(len(self.orders(self.case.worker)), 2)
        prompt = self.orders(self.case.worker)[-1]["text"]
        self.assertIn(DEFECT, prompt)
        self.assertIn(defect, prompt)
        correction, = self.placed("SWE", self.s.commit)
        self.correct_value(correction, 1)
        self.restart()
        goal, = self.placed("QA", self.s.commit)
        reviewer = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.assertIn(defect, self.orders(reviewer)[-1]["text"])
        self.assertIn(DEFECT, self.orders(reviewer)[-1]["text"])
        self.assertEqual(self.case.charges(), 5)
        self.assertEqual(self.history()["reassessments"], 1)

    def test_confirmed_service_recheck_pass_is_independently_recordable(self):
        self.reject(record=False)
        self.restart()
        self.w.lose_order_ack = False
        correction, = self.placed("SWE", self.s.commit)
        self.correct_value(correction, 1)
        self.w.observe_review = True
        self.expect_recheck()
        self.record_service_review(4, retained=True, report=self.verify_value)

    def verify_value(self, state):
        worker = state["attempts"][-1]["agent_id"]
        self.assertNotIn(worker, (self.case.worker, self.g.lead))
        findings = state["delivery"]["review_findings"]
        key, = findings
        self.assertEqual(findings[key]["reviewer"], worker)
        self.assertTrue(findings[key]["changed"])
        self.assertIn(key, self.orders(worker)[-1]["text"])
        self.assertEqual(self.h.git_at(self.h.cwd, "show", self.s.commit + ":value"), "1")
        disposition = {key: dict(outcome="fixed", check="Read value at " + self.s.commit,
                                 observed="The file contains 1 instead of the rejected 0.")}
        return "Review dispositions: " + json.dumps(disposition) + "\nPASS"

    def test_new_service_qa_rejects_wrong_event_and_preserves_verified_pass(self):
        self.case.start()
        self.s.settle(self.case.root, 1)
        self.w.observe_review = True
        self.restart()
        goal, = self.placed("QA", self.s.commit)
        reviewer = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.assertEqual(self.accept(reviewer, goal)["role"], "QA")
        self.record_service_review(2, retained=False)

    def record_service_review(self, charges, *, retained, pending_writer=False, report=None):
        goal, original, labels = self.w.observer
        state = self.h.state(goal)
        attempt = state["attempts"][-1]
        self.assertEqual("correction" in attempt, retained)
        worker = attempt["agent_id"]
        with delivery._snapshot(self.h.project) as db:
            watch = dispatch.reply._registered(db, goal, state["watch_intent"])
        import socket
        import time

        answer = report(state) if report else "PASS"
        self.h.finish(worker, answer)
        sdk = self.h.cli / "node_modules/@getpaseo/client/fixture.js"
        start = "  fetchAgentTimeline:async(id,options)=>{"
        initial = sdk.read_text()
        self.assertIn(start, initial)
        sdk.write_text(initial.replace(start, """
  subscribeAgentTimeline(id, callback) {
    this.send = event => callback({type:"agent_stream",payload:{agentId:id,event,
        timestamp:"2030-01-01T00:00:00.000Z", subscriptionId:"sub"}});
    return {subscriptionId:"sub",ready:Promise.resolve(),release:async()=>{}};
  },
  async fetchAgentTimeline(id,options) {
    if (this.send && !this.done) {
      const page=load().pages[id];
      if (!this.ready) {
        this.ready=true;
        page.entries=page.entries.slice(0,-2);
        const end=page.entries.at(-1).seqEnd;
        Object.assign(page.window,{maxSeq:end,nextSeq:end+1});
        Object.assign(page.agent,{status:"idle",activeTurn:null});
        return page;
      }
      this.done=true;
      const {turnId,provider,item}=page.entries.at(-2);
      this.send({type:"timeline",provider,item});
      this.send({type:"turn_started",provider,turnId});
      this.send({type:"turn_completed",provider,turnId,metrics:page.entries.at(-1).turnMetrics});
    }
"""))
        operation = dispatch.review_witness._operation(original, labels, int(time.time()*1000)+9000)
        left, right = socket.socketpair()
        try:
            if not retained:
                stream = sdk.read_text()
                sdk.write_text(stream.replace('provider,item});', 'provider,item:{...item,messageId:"other"}});'))
                other, client = socket.socketpair()
                with other, client:
                    self.assertFalse(dispatch.continuation.foreground(attempt, operation, lambda: "running",
                                                                      ready_fd=client.fileno()))
                    other.settimeout(1)
                    self.assertEqual(other.recv(1), b"+")
                sdk.write_text(stream)
            with left, right:
                event = dispatch.continuation.foreground(attempt, operation, lambda: "running",
                                                          ready_fd=right.fileno())
                left.settimeout(1)
                self.assertEqual(left.recv(1), b"+")
        finally:
            sdk.write_text(initial)
        self.assertTrue(event)
        dispatch.review_witness._persist(self.h.project, goal, original, watch, event)
        self.restart()
        self.assertIn("reply_proof", self.h.state(goal))
        self.assertEqual(self.history()["results"], charges-1-pending_writer)
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            result, _ = self.h.record(goal, outcome="verified", executor=worker,
                                      evidence=dict(revision=self.s.commit, role="QA", order=goal,
                                                    answer=answer, verdict="pass"))
        self.assertTrue(result["recorded"])
        rows = self.restart()
        self.assertEqual(self.history()["results"], charges-pending_writer)
        self.assertEqual(self.case.charges(), charges)
        return rows

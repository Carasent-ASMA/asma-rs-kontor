"""Real linked Git, Fleet CAS, guidance and settlement with the local provider double."""
import json
import os
import shutil
import sqlite3
import unittest
from unittest.mock import patch

import test_fleet_delivery as leases
import test_fleet_goal as goals
from kontor_fleet import delivery, guidance, lifecycle

AUD = "team/example/audit"
QA = "team/example/check"


class LifecycleTests(unittest.TestCase):
    def setUp(self):
        self.wait = leases.d.reply.wait
        case = self.case = leases.DeliveryTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        h = self.h = case.h
        config = h.config / "tooling.yml"
        config.write_text(config.read_text().replace("check: QA", "check: QA, audit: AUD"))
        policy = h.config / "fleet.yml"
        policy.write_text(policy.read_text().replace("rules:", f"  {AUD}: check\nrules:"))
        self.goal = case.grant = goals.delegate(case.grant, case.place, limits=dict(financial=[110, 20, 10], compute=[1000, 0, 100]))
        self.terms = json.loads(self.goal.read_text())["terms"]
        self.extension = dict(schema="kontor/lifecycle@1", terms_hash=guidance._hash(self.terms),
                              authorization="b"*64, reviewers={
                                  "AUD": dict(binding=AUD, routes=[]), "QA": dict(binding=QA, routes=[])})
        self.history = []

    def adopt(self):
        with self.assertRaisesRegex(ValueError, "operator_required"):
            lifecycle.adopt(self.goal.stem, self.extension)
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            for _ in range(2):
                self.assertEqual(lifecycle.adopt(self.goal.stem, self.extension), guidance._hash(self.extension))

    def test_an_open_order_continues_after_adoption(self):
        self.case.start()
        self.adopt()
        self.assertEqual(self.case.deliver()["status"], "accepted")

    def settle(self, goal, value):
        h = self.h
        worker = self.case.worker
        h.finish(worker, "Implementation ready.")
        commit = h.commit_file("value", str(value))
        h.record(goal, outcome="verified", executor=worker, evidence={"revision": commit})
        h.world.close_worker(worker)
        h.world.write()
        self.receipt = h.root / (goal+".evidence.json")
        self.commit = commit
        self.writer = goal

    def propose(self, role="AUD"):
        task = getattr(self, "review_task", "SYN-2")
        h = self.h
        bundle = h.root / (role + self.commit)
        if not bundle.exists():
            bundle.mkdir(mode=0o700)
            (bundle / "links").mkdir(mode=0o700)
            brief = h.root / role
            brief.write_text(f"{role} • {task} • Review the change\nCheck the implementation.")
            (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
            doc = bundle / (role + ".md")
            doc.write_text(f"Verified {role} v1\nCheckout: {h.cwd}\nCommit: {self.commit}\nRead links/0001.\n")
            doc.chmod(0o600)
        return lifecycle.cycle(h.root, "SYN-1", task, role, h.root / role, bundle, self.receipt)

    def files(self, proposal):
        files = []
        for key in ("assignment", "placement"):
            path = self.h.root / key
            path.write_text(json.dumps(proposal[key]))
            files.append(path)
        return files

    def terminal(self, job, placement, binding, verdict, *, answer=None):
        h = self.h
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_bytes()

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            h.terminal_event(attempt["agent_id"], answer if answer is not None else verdict.upper())
            return self.wait(state, attempt, labels, rows, 8)

        try:
            with patch.object(leases.d.reply, "wait", new=complete):
                response = h.deliver(job, placement, binding=binding, excluded=("red",))
                self.assertEqual(response["status"], "reply_observed")
        finally:
            sdk.write_bytes(original)

    def verify(self, role, verdict, *, during=lambda: None, issued=None, report=None):
        h = self.h
        proposal = issued or self.propose(role)
        if issued is None:
            self.assertEqual(self.propose(role), proposal)
        job, placement = self.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        binding = proposal["binding"]
        preview = delivery.preflight(h.root, binding, job, placement)
        self.assertEqual(preview["status"], "ready", preview)
        dispatch = h.deliver(job, placement, binding=binding, excluded=("red",))
        self.assertEqual(dispatch["status"], "accepted")
        reviewer = h.state(goal)["attempts"][-1]["agent_id"]
        self.assertNotEqual(reviewer, self.case.worker)
        h.world.process_requests()
        if issued is not None:
            self.assertEqual(self.propose(role), issued)
        during()
        answer = report(h.state(goal)) if report else verdict.upper()
        self.terminal(job, placement, binding, verdict, answer=answer)
        result, digest = h.record(goal, outcome="verified", executor=reviewer,
                                  evidence={"revision": self.commit, "verdict": verdict, "role": role, "answer": answer,
                                            "order": goal})
        self.assertTrue(result["recorded"])
        h.world.close_worker(reviewer)
        h.world.write()
        self.assertEqual(delivery.preflight(h.root, binding, job, placement)["reason"], "existing_order")
        return reviewer, digest

    def reassess(self, auditor, digest):
        h = self.h
        receipt = json.loads(self.receipt.read_text())
        failed = dict(assignment_id=receipt["assignment_id"], outcome="failed", executor=self.case.worker,
                      verifier=auditor, original_evidence_hash=leases.fixture.sha_file(self.receipt))
        path = h.root / (self.writer+"-adverse-evidence.json")
        path.write_text(json.dumps(dict(failed, evidence={"revision": self.commit, "audit": digest})))
        request = h.root / "reassess.json"
        request.write_text(json.dumps(dict(failed, original_evidence_path=str(self.receipt), evidence_path=str(path))))
        guidance.record(h.root, request)
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            self.propose()
        return receipt, path

    def test_reassessment_before_adverse_observation(self):
        from test_fleet_intermediate_tools import success

        h = self.h
        config = h.config / "fleet.yml"
        config.write_text(config.read_text().replace(
            "check: [[check-model@high], [build-model@high]]", "check: [[claude-model@high]]"))
        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        proposal = self.propose()
        job, placement = self.files(proposal)
        goal = proposal["assignment"]["goal_id"]

        def attach():
            return h.deliver(job, placement, binding=AUD, excluded=("red",))["status"]

        attach()
        reviewer = h.state(goal)["attempts"][-1]["agent_id"]
        h.world.process_requests()
        agent = h.world.agents[reviewer]
        h.world.add_entry(agent, success(), agent["current_turn"])
        answer = "Adverse finding\nREJECT"
        h.finish(reviewer, answer)
        digest = "a"*64
        self.reassess(reviewer, digest)
        before = len(h.world.requests())
        self.assertEqual(attach(), "review_unconfirmed")
        self.assertTrue(h.state(goal)["review_end"]["adverse"])
        self.assertNotIn("reply_proof", h.state(goal))
        self.assertEqual(len(h.world.requests()), before)
        receipt, _ = h.record(goal, outcome="intervention", verifier=leases.LEAD, executor=reviewer,
                              evidence=dict(role="AUD", revision=self.commit, answer=answer,
                                            verdict="unconfirmed_reject"))
        self.assertTrue(receipt["recorded"])
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            self.propose()
        h.world.close_worker(reviewer)
        h.world.write()
        self.case.now += 301
        self.correct(reviewer, digest, "Correct independently confirmed defect")
        self.assertEqual(h.state("correct-1")["attempts"][-1]["agent_id"], self.case.worker)
        self.assertNotEqual(self.propose()["assignment"]["goal_id"], goal)

    def correct(self, auditor, digest, strategy):
        h = self.h
        receipt, path = self.reassess(auditor, digest)
        n = len(self.history)+1
        self.history.append(dict(assignment_id=receipt["assignment_id"], goal_id=self.writer,
                                 evidence=leases.fixture.sha_file(path), rejected_commit=self.commit,
                                 findings=strategy, round=n))
        goal = f"correct-{n}"
        job, place, _ = h.native_bundle_and_intent(
            goal=goal, original_goal=self.writer, original_route=h.route(), worker=self.case.worker,
            rejected_commit=self.commit, original_commit=h.original_commit, findings=strategy,
            title="SWE • SYN-2 • Repair", history=self.history, round_number=n,
            workspace_digest="1"*64, module_digest="2"*64)
        raw = json.loads(place.read_text())
        raw.pop("expires_at")
        intent = raw["correction"]
        intent.pop("remaining_budget")
        intent.pop("original_expires_at")
        if n >= 2:
            intent["recovery_authorization"] = dict(owner=leases.LEAD, worker=self.case.worker, goal=goal,
                                                      evidence=intent["evidence"], reason=strategy)
        place.write_text(json.dumps(raw))
        self.assertEqual(h.deliver(job, place)["status"], "accepted")
        self.assertEqual(h.state(goal)["attempts"][-1]["agent_id"], self.case.worker)
        h.world.process_requests()
        self.settle(goal, n)

    def test_task_review_scope_and_pinned_replay(self):
        """Exercise both review roles and regenerate a pre-upgrade child."""
        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        for role in ("QA", "AUD"):
            with self.subTest(role=role):
                proposal = self.propose(role)
                job = proposal["assignment"]
                brief = job["brief"]
                self.assertIn("Check the implementation.", brief)
                self.assertIn(f"Reviewed revision: {self.commit}", brief)
                self.assertNotIn("Review data:", brief)
                for instruction in (
                    "agreed criteria", "affected callers and contracts",
                    "unresolved findings", "target integration",
                    "unchanged inputs", "mandatory checks",
                    "concrete impact", "low severity", "preferences",
                ):
                    self.assertIn(instruction, brief)
                if role == "QA":
                    # Admit the exact old format, as if issued before upgrade.
                    start = brief.index("\nIndependently check the agreed criteria")
                    end = brief.index("\nEnd the final reply", start)
                    job["brief"] = brief[:start] + brief[end:]
                self.verify(role, "pass", issued=proposal)
        self.assertEqual(self.case.charges(), 3)

    def test_repeat_independent_verification(self):
        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        for strategy in ("Repair validation", "Diagnose alias collision and change lookup order"):
            self.verify("QA", "pass")
            auditor, digest = self.verify("AUD", "reject")
            self.case.now += 301
            self.correct(auditor, digest, strategy)
        self.verify("QA", "pass")
        self.verify("AUD", "pass")
        self.assertEqual(self.case.charges(), 9)
        self.adopt()  # Replaying an unchanged adoption spends nothing.
        with delivery._snapshot(self.h.project) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM reassessments").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM results").fetchone(), (9,))

    def test_retained_policy_evidence_survives_selection_change(self):
        from kontor_fleet.project import Project

        h = self.h
        config = h.root / "registered"
        shutil.copytree(h.config, config / "orchestration")
        machine = Project(config)
        original = machine.bind()
        self.case.start()
        self.settle(self.case.root, 0)
        self.adopt()
        proposed = self.propose()
        job, place = self.files(proposed)
        fleet = config / "orchestration/fleet.yml"
        fleet.write_text(fleet.read_text() + "\n# reviewed policy revision\n")
        current = machine.current(force=True)
        self.assertNotEqual(original, current)

        def check(receipt=self.receipt):
            return lifecycle.cycle(current, "SYN-1", "SYN-2", "AUD", h.root / "AUD",
                                   h.root / ("AUD" + self.commit), receipt)

        with self.assertRaisesRegex(ValueError, "absolute_writer_receipt_required"):
            check(self.receipt.name)
        self.assertEqual(check(), proposed)
        with delivery._snapshot(h.project) as db:
            self.assertEqual(lifecycle.contributors(db, current, self.goal.stem, "SYN-2"), {"red"})
        self.assertEqual(delivery.preflight(current, AUD, job, place)["status"], "ready")
        with self.assertRaisesRegex(ValueError, "missing_history"):
            lifecycle.contributors(None, current, self.goal.stem, "SYN-2")
        self.assertEqual(machine.selected(), current)
        # The legacy writer has only its pinned guidance scope. A later
        # attempt records another policy in which the same model has a new vendor.
        mixed = sqlite3.connect(":memory:")
        self.addCleanup(mixed.close)
        with delivery._snapshot(h.project) as db:
            db.backup(mixed)
        state = h.state(self.case.root)
        first, = state["attempts"]
        first.pop("writer_policy")
        fleet.write_text(fleet.read_text().replace("vendor: red,", "vendor: orange,"))
        reclassified = machine.current(force=True)
        with delivery._snapshot(h.project) as db:
            self.assertEqual(lifecycle.contributors(db, reclassified, self.goal.stem, "SYN-2"), {"red", "orange"})
        state["attempts"].append(dict(first, writer_policy=leases.fixture.sha_file(fleet)))
        mixed.execute("UPDATE dispatch SET body=? WHERE goal=?", (json.dumps(state), self.case.root))
        self.assertEqual(lifecycle.contributors(mixed, current, self.goal.stem, "SYN-2"), {"red", "orange"})
        self.assertEqual(machine.selected(), reclassified)
        # A pre-goal writer on a planned task must match the original scope.
        original_record = delivery._read(self.goal.stem, envelope=True)
        planned = dict(self.extension, planned={"SYN-3": str(h.root / "future")})
        old = dict(state, attempts=[dict(first, work_key=["SWE", "SYN-3"], writer_epic=None)])
        old.pop("delivery")
        mixed.execute("UPDATE dispatch SET body=? WHERE goal=?", (json.dumps(old), self.case.root))
        with patch.object(delivery, "_read", return_value=dict(original_record, lifecycle=planned)):
            self.assertEqual(lifecycle.contributors(mixed, current, self.goal.stem, "SYN-3"), {"red"})
            old["attempts"][0]["work_key"][0] = "DEV"
            mixed.execute("UPDATE dispatch SET body=? WHERE goal=?", (json.dumps(old), self.case.root))
            with self.assertRaisesRegex(ValueError, "missing_history"):
                lifecycle.contributors(mixed, current, self.goal.stem, "SYN-3")
        original.rename(original.with_name("not-a-snapshot"))
        with self.assertRaisesRegex(ValueError, "missing_history"):
            check()
        self.assertEqual(machine.selected(), reclassified)

    def test_publisher_serializes_stops_with_adoption(self):
        from kontor_fleet import supervision

        self.adopt()
        identity = self.goal.stem
        original = json.loads(self.goal.read_text())
        with self.assertRaisesRegex(ValueError, "operator_required"):
            lifecycle.set_status(identity, "paused")
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            with supervision.owner(self.h.project, "publish-" + identity) as held:
                self.assertTrue(held)
                with self.assertRaisesRegex(ValueError, "publisher_busy"):
                    lifecycle.set_status(identity, "paused")
            lifecycle.set_status(identity, "paused")
            with self.assertRaisesRegex(ValueError, "paused"):
                lifecycle.adopt(identity, self.extension)
            lifecycle.set_status(identity, "active", expected="paused")
            self.assertEqual(json.loads(self.goal.read_text()), original)
            lifecycle.set_status(identity, "revoked")
            with self.assertRaises(ValueError):
                lifecycle.set_status(identity, "active", expected="revoked")
            self.assertEqual(json.loads(self.goal.read_text()), dict(original, status="revoked"))

    def test_adapters_require_the_original_writer_pin(self):
        from test_fleet_dispatch import InstructionCheckoutTests
        from kontor_fleet import continuation

        case = InstructionCheckoutTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        anchor, _ = continuation.snapshot(case.place)
        attempt = dict(writer_instruction_digest=case.place["instruction_digest"])
        state = dict(attempts=[attempt], recovery=dict(checkout=anchor))

        def check():
            lifecycle._writer_checkout(case.root, case.place["commit"], state)

        check()
        extra = case.root / "extra"
        extra.write_text("dirty")
        with self.assertRaises(ValueError):
            check()
        extra.unlink()
        attempt.clear()
        check()
        state["recovery"]["checkout"] = "0"*64
        with self.assertRaises(ValueError):
            check()
        state["recovery"]["checkout"] = anchor
        (case.root / ".cursor/rules/example.mdc").write_text("changed")
        for pin in ({}, dict(writer_instruction_digest=case.place["instruction_digest"])):
            attempt.update(pin)
            with self.assertRaises(ValueError):
                check()

    def test_new_writer_needs_exact_revision_before_settlement(self):
        self.adopt()
        self.case.start()
        h = self.h
        goal = self.case.root
        h.finish(self.case.worker, "Done.")
        h.commit_file(".gitignore", "node_modules/\nAGENTS.local.md\n")
        commit = h.commit_file("value", "1")
        dependency = h.cwd / "node_modules/pkg/CLAUDE.md"
        dependency.parent.mkdir(parents=True)
        dependency.write_text("dependency")
        with self.assertRaises(ValueError):
            lifecycle.verified_qa.checkout(h.cwd, commit)
        override = h.cwd / "AGENTS.local.md"
        override.write_text("override")
        with self.assertRaisesRegex(ValueError, "exact clean writer revision"):
            h.record(goal, outcome="verified", executor=self.case.worker, evidence=dict(revision=commit))
        override.unlink()
        for payload in (dict(checks=["passed"]), dict(revision=h.original_commit), dict(revision="HEAD")):
            with self.assertRaisesRegex(ValueError, "exact clean writer revision"):
                h.record(goal, outcome="verified", executor=self.case.worker, evidence=payload)
        self.assertTrue(h.record(goal, outcome="verified", executor=self.case.worker,
                                 evidence=dict(revision=commit))[0]["recorded"])

    def test_operator_can_confirm_unlabelled_success_without_rewriting_it(self):
        self.case.start()
        h = self.h
        self.writer = self.case.root
        h.finish(self.case.worker, "Done.")
        self.commit = h.commit_file("value", "1")
        _, digest = h.record(self.writer, outcome="verified", executor=self.case.worker,
                             evidence=dict(checks=["passed"]))
        self.receipt = h.root / (self.writer + ".evidence.json")
        original = self.receipt.read_bytes()
        self.adopt()
        with self.assertRaisesRegex(ValueError, "independent_revision_required"):
            self.propose()
        report = h.root / "confirmation.json"
        assignment = json.loads(original)["assignment_id"]
        facts = dict(assignment_id=assignment, evidence_hash=digest, revision=self.commit,
                     verifier="f523124b-ea71-4309-a109-923955d718cb", checks=["checked exact export"], outcome="verified")
        report.write_text(json.dumps(facts))
        report.chmod(0o600)

        def confirm():
            return lifecycle.adopt(self.goal.stem, self.extension, verification=("SYN-2", self.receipt, report))

        with self.assertRaisesRegex(ValueError, "operator_required"):
            confirm()
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            for change in (dict(evidence_hash="0"*64), dict(revision=h.original_commit),
                           dict(verifier=self.case.worker), dict(verifier=leases.LEAD), dict(checks=[])):
                report.write_text(json.dumps(dict(facts, **change)))
                with self.assertRaises(ValueError):
                    confirm()
            report.write_text(json.dumps(facts))
            self.assertEqual(confirm(), guidance._hash(self.extension))
            self.assertEqual(confirm(), guidance._hash(self.extension))
            report.write_text(json.dumps(dict(facts, checks=["other"])))
            with self.assertRaisesRegex(ValueError, "checkpoint_mismatch"):
                confirm()
        self.assertEqual(self.receipt.read_bytes(), original)
        self.assertEqual(self.propose()["placement"]["commit"], self.commit)
        self.assertEqual(self.case.charges(), 1)

    def test_prior_fourth_failure_must_be_named_at_adoption(self):
        self.case.start()
        self.h.finish(self.case.worker, "Still failing.")
        _, digest = self.h.record(self.case.root, outcome="failed", executor=self.case.worker)
        # Model the old fourth-failure marker on an isolated dispatch row.
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE dispatch SET body=json_set(body,'$.correction_proof',json(?)) WHERE goal=?",
                       (json.dumps(dict(round=3)), self.case.root))
        holds = lifecycle.count_holds(self.goal.stem)
        self.assertEqual(list(holds.values()), [digest])
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            with self.assertRaisesRegex(ValueError, "unreviewed_count_holds"):
                lifecycle.adopt(self.goal.stem, self.extension)
            self.extension["count_holds"] = holds
            lifecycle.adopt(self.goal.stem, self.extension)
        self.assertEqual(lifecycle.count_holds(self.goal.stem), holds)

    def test_upgrade_retains_pins_stop_and_spend(self):
        self.case.start()
        self.settle(self.case.root, 0)
        with self.assertRaisesRegex(ValueError, "review_not_delegated"):
            self.propose()
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            with self.assertRaisesRegex(ValueError, "goal_changed"):
                lifecycle.adopt(self.goal.stem, dict(self.extension, terms_hash="c"*64))
        self.adopt()
        self.assertEqual(self.case.charges(), 1)
        proposal = self.propose()
        record = json.loads(self.goal.read_text())
        for status in ("paused", "revoked", "completed", "stopped"):
            self.goal.write_text(json.dumps(dict(record, status=status)))
            with self.assertRaisesRegex(ValueError, status):
                self.propose()
        self.goal.write_text(json.dumps(record))
        for change in ({"task": "SYN-3"}, {"cwd": "/"}, {"commit": self.h.original_commit},
                      {"writer_receipt": str(self.goal)}, {"writer_receipt": ""}):
            job, place = self.files(dict(proposal, placement=dict(proposal["placement"], **change)))
            self.assertNotEqual(delivery.preflight(self.h.root, AUD, job, place)["status"], "ready")
        self.receipt.write_text(self.receipt.read_text()+" ")
        with self.assertRaisesRegex(ValueError, "checkpoint_mismatch"):
            self.propose()
        self.assertEqual(self.case.charges(), 1)

    def test_explicit_plan_extends_narrow_record_without_duplicating_authority(self):
        case = goals.checkpoint.CheckpointRecovery()
        case.setUp()
        self.addCleanup(case.doCleanups)
        h = case.host
        goal = goals.delegate(case.grant(), case.place)
        data = json.loads(goal.read_text())
        terms = data["terms"]
        name, = terms["tasks"]
        terms["tasks"][name]["brief_hash"] = guidance._hash(json.loads(case.job.read_text())["brief"])
        key = delivery.goal_id(h.project, terms["epic"], name)
        narrow = goal.rename(goal.with_name(key+".json"))
        narrow.write_text(json.dumps(data))
        raw = json.loads(case.place.read_text())
        raw.pop("delivery_id")
        case.place.write_text(json.dumps(raw))
        self.assertEqual(h.deliver(case.job, case.place)["status"], "accepted")
        future = h.root / "future"
        self.extension.update(planned={"SYN-3": str(future)}, terms_hash=guidance._hash(terms),
                              repository=lifecycle._repository(h.cwd))
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            with self.assertRaisesRegex(ValueError, "checkout_changed"):
                lifecycle.adopt(key, dict(self.extension, repository="/wrong"))
            lifecycle.adopt(key, self.extension)
        with delivery._snapshot(h.project) as db:
            self.assertEqual(delivery._enrolled(db, h.project, terms["epic"], "SYN-3"),
                             (key, self.extension["terms_hash"]))
            self.assertEqual(delivery._enrolled(db, h.project, terms["epic"], "SYN-4"), (None, None))
        h.git_at(h.cwd, "worktree", "add", "-q", "--detach", str(future), "HEAD")
        place = {k: raw[k] for k in ("project_id", "commit", "epic")}
        place.update(task="SYN-3", cwd=str(future), workspace_id="other")
        delivery.inherit(h.project, place, None)
        self.assertEqual(place["delivery_id"], key)
        self.assertEqual(delivery.task_terms(place)["baseline"], place["commit"])
        with self.assertRaises(ValueError):
            delivery.task_terms(dict(place, cwd=str(h.cwd)))
        with self.assertRaises(ValueError):
            delivery.task_terms(dict(place, task="SYN-4"))

    def test_contributor_and_verdict_separation(self):
        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        proposal = self.propose()
        job, placement = self.files(proposal)
        self.assertEqual(proposal["excluded_vendors"], ["red"])
        with self.assertRaisesRegex(ValueError, "contributor"):
            self.h.deliver(job, placement, binding=AUD, excluded=("green",))
        self.assertEqual(self.case.charges(), 1)
        goal = proposal["assignment"]["goal_id"]
        self.h.deliver(job, placement, binding=AUD, excluded=("red",))
        worker = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.h.world.process_requests()
        payload = dict(role="AUD", revision=self.commit, verdict="reject", answer="REJECT")
        with self.assertRaises(ValueError):
            self.h.record(goal, outcome="verified", executor=worker, evidence=payload)
        self.terminal(job, placement, AUD, "reject")
        with self.assertRaises(ValueError):
            self.h.record(goal, outcome="verified", executor=worker, evidence=dict(payload, verdict="pass", answer="PASS"))
        for change in (dict(role="QA"), dict(verdict="unknown"), dict(revision="f"*40)):
            with self.assertRaises(ValueError):
                self.h.record(goal, executor=worker, evidence=dict(payload, **change))
        with self.assertRaises(ValueError):
            self.h.record(goal, executor=worker, verifier=self.case.worker, evidence=payload)
        self.assertTrue(self.h.record(goal, outcome="verified", executor=worker, verifier=leases.LEAD,
                                     evidence=payload)[0]["recorded"])

    def test_malformed_review_never_passes_and_can_be_checked_again(self):
        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        order = self.propose()
        job, place = self.files(order)
        self.h.deliver(job, place, binding=AUD, excluded=("red",))
        self.h.world.process_requests()
        goal = order["assignment"]["goal_id"]
        reviewer = self.h.state(goal)["attempts"][-1]["agent_id"]
        self.terminal(job, place, AUD, "**reject**")
        raw = dict(revision=self.commit, role="AUD", answer="**REJECT**")
        for verdict in ("pass", "reject", "hold"):
            with self.assertRaises(ValueError):
                self.h.record(goal, outcome="inconclusive" if verdict == "hold" else "verified",
                              executor=reviewer, verifier=leases.LEAD, evidence=dict(raw, verdict=verdict))
        self.h.record(goal, outcome="inconclusive", executor=reviewer, verifier=leases.LEAD,
                      evidence=dict(raw, verdict="unreadable"))
        self.assertNotEqual(self.propose()["assignment"]["goal_id"], goal)

    def test_same_revision_recheck_explains_wait_and_preserves_order(self):
        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        h = self.h
        first = self.propose()
        job, place = self.files(first)
        goal = first["assignment"]["goal_id"]
        h.deliver(job, place, binding=AUD, excluded=("red",))
        h.world.process_requests()
        reviewer = h.state(goal)["attempts"][-1]["agent_id"]
        self.terminal(job, place, AUD, "hold")
        h.record(goal, outcome="inconclusive", executor=reviewer, verifier=leases.LEAD,
                 evidence=dict(revision=self.commit, role="AUD", answer="HOLD", verdict="hold"))
        successor = self.propose()
        job, place = self.files(successor)
        count = len(h.world.requests())
        with self.assertRaisesRegex(ValueError, "unload.*60.*idle minutes.*5 minutes"):
            h.deliver(job, place, binding=AUD, excluded=("red",))
        self.assertEqual(len(h.world.requests()), count)
        self.assertEqual(self.case.charges(), 2)
        h.world.close_worker(reviewer)
        h.world.write()
        receipt = h.deliver(job, place, binding=AUD, excluded=("red",))
        self.assertEqual(receipt["status"], "accepted")
        second = h.state(successor["assignment"]["goal_id"])["attempts"][-1]["agent_id"]
        self.assertNotEqual(second, reviewer)

    def test_confirmed_hold_replaces_reviewer_but_no_counter_approves_spending(self):
        from kontor_fleet import recovery_events

        self.adopt()
        self.case.start()
        self.settle(self.case.root, 0)
        first = self.propose()
        job, placement = self.files(first)
        self.h.deliver(job, placement, binding=AUD, excluded=("red",))
        self.h.world.process_requests()
        goal = first["assignment"]["goal_id"]
        state = self.h.state(goal)
        reviewer = state["attempts"][-1]["agent_id"]
        self.terminal(job, placement, AUD, "hold")
        self.h.record(goal, outcome="inconclusive", executor=reviewer, verifier=leases.LEAD,
                      evidence=dict(revision=self.commit, role="AUD", answer="HOLD", verdict="hold"))
        self.h.world.close_worker(reviewer)
        successor = self.propose()
        self.assertNotEqual(first["assignment"]["goal_id"], successor["assignment"]["goal_id"])
        self.assertEqual(self.propose(), successor)
        self.assertIn(successor["predecessor"], successor["assignment"]["brief"])
        self.assertEqual(self.case.charges(), 2)
        parked = dict(state, correction_proof=dict(lineage=[1, 2, 3, 4]))
        event = recovery_events._incident(parked, dict(status="active"), ("failed", "evidence"), None)
        self.assertEqual(event[0], "parked")
        parked["delivery"].pop("lifecycle")
        self.assertEqual(recovery_events._incident(parked, dict(status="active"), ("failed", "evidence"), None)[0], "parked")
        with self.assertRaisesRegex(ValueError, "financial_exhausted"):
            with delivery._snapshot(self.h.project) as db:
                delivery._budget(db, self.goal.stem, self.terms, debit=8)

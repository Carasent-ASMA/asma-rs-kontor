"""Trusted operator recovery for one parked standalone supervised ticket."""

from __future__ import annotations

import json
import os
import sys
import unittest
import uuid
from contextlib import contextmanager
from copy import deepcopy
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0,
    str(
        Path(__file__).resolve().parents[2]
        / "workflow/skills/epic-orchestration/scripts"
    ),
)
sys.path.insert(0, str(Path(__file__).resolve().parent))

import test_fleet_lead_corrections as lead  # noqa: E402
import test_fleet_supervised_corrections as fixture  # noqa: E402
from kontor_fleet import delivery, dispatch as d, guidance, reconciliation, standalone  # noqa: E402

BINDING_SWE = fixture.BINDING_SWE
LEAD = fixture.LEAD


class StandaloneRecoveryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.h = fixture.SupervisedCorrectionTests()
        cls.h.setUp()
        cls.enterClassContext(
            patch.object(d.supervision, "registration", lambda *_: cls.h.world.grant)
        )
        cls.prior = []
        cls.old_project = lead.PROJECT_NAME
        cls.old_space = lead.SPACE_NAME
        lead.PROJECT_NAME = "DESK • TICKETS"
        lead.SPACE_NAME = "TSW • SYN-2 • Write checks"
        cls.h.world.write()
        cls.root = cls.h.root
        cls.approach = (
            "Replace the guessed sequence handling with a directly checked invariant "
            "and add a boundary regression test."
        )
        cls.plan = (
            "Run the boundary regression test and the focused standalone recovery tests; "
            "verify the rejected revision is repaired without touching instructions."
        )
        try:
            cls.template = cls.build_chain()
        except Exception:
            cls.tearDownClass()
            raise

    @classmethod
    def tearDownClass(cls):
        lead.PROJECT_NAME = cls.old_project
        lead.SPACE_NAME = cls.old_space
        cls.h.doCleanups()

    @staticmethod
    def _pinned(relative):
        first = relative.parts[0]
        return (
            ".git" in relative.parts
            or first in ("checkout", "workspace", "source-repo")
            or first.endswith("-bundle")
        )

    @classmethod
    def _snapshot_tree(cls, root):
        saved = {}
        for path in root.rglob("*"):
            relative = path.relative_to(root)
            if cls._pinned(relative):
                continue
            if path.is_symlink():
                saved[relative] = ("link", os.readlink(path))
            elif path.is_file():
                saved[relative] = (
                    "file",
                    path.stat().st_mode & 0o777,
                    path.read_bytes(),
                )
        return saved

    @classmethod
    def _restore_tree(cls, root, saved):
        for path in sorted(root.rglob("*"), key=lambda p: len(p.parts), reverse=True):
            relative = path.relative_to(root)
            if cls._pinned(relative):
                continue
            if (path.is_symlink() or path.is_file()) and relative not in saved:
                path.unlink()
        for relative, item in saved.items():
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            if item[0] == "link":
                if path.exists() or path.is_symlink():
                    path.unlink()
                path.symlink_to(item[1])
            else:
                _, mode, data = item
                if path.is_symlink():
                    path.unlink()
                elif path.exists():
                    path.chmod(0o600)
                path.write_bytes(data)
                path.chmod(mode)

    def setUp(self):
        self.saved_files = self._snapshot_tree(self.root)
        self.saved_cli = self._snapshot_tree(self.h.cli)
        self.saved_world = {
            key: deepcopy(value)
            for key, value in vars(self.h.world).items()
            if key not in ("test", "real_run", "cli", "root", "cwd")
        }

    def tearDown(self):
        self._restore_tree(self.root, self.saved_files)
        vars(self.h.world).update(deepcopy(self.saved_world))
        self.h.world.write()
        self._restore_tree(self.h.cli, self.saved_cli)

    @contextmanager
    def operator(self):
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            yield

    @classmethod
    def _standalone_placement(cls, **kwargs):
        job, place, intent = cls.h.native_bundle_and_intent(**kwargs)
        data = json.loads(place.read_text())
        data.pop("epic", None)
        data["ticket_topic"] = "Write checks"
        place.write_text(json.dumps(data))
        return job, place, intent

    @classmethod
    def _decision(cls, *, expires_after=2000, approach=None, authorization="a" * 64):
        return dict(
            prior_authorizations=deepcopy(cls.prior),
            authorization=authorization,
            approach=cls.approach if approach is None else approach,
            verification_plan=cls.plan,
            expires_at=fixture.utc_after(expires_after),
        )

    @classmethod
    def build_chain(cls):
        h = cls.h
        deadline = fixture.utc_after(7200)
        original_goal = "standalone-original"
        title = "SWE • SYN-2 • Implement"
        bundle = cls.root / "original-bundle"
        digest, directive = fixture.write_swe_bundle(
            bundle,
            cwd=h.cwd,
            commit=h.original_commit,
            workspace=h.workspace,
            workspace_commit=h.workspace_commit,
            workspace_digest="3" * 64,
            module_digest="4" * 64,
        )
        brief = f"{title}\nOriginal implementation.\nBaseline: {h.original_commit}\nExpires: {deadline}\n{directive}"
        job = h.write_assignment(
            original_goal, "SWE", "implementation", "consequential", brief
        )
        place = h.write_placement(
            original_goal,
            commit=h.original_commit,
            bundle=bundle,
            digest=digest,
            ticket_topic="Write checks",
            expires=deadline,
        )
        assert h.deliver(job, place)["status"] == "accepted"
        h.world.process_requests()
        (worker,) = h.world.agents
        h.finish(worker, "Initial implementation.")
        commit1 = h.commit_file(
            "standalone-rejected-1.txt", "first rejected revision\n"
        )
        recorded, evidence1 = h.record(
            original_goal,
            outcome="failed",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": commit1, "check": "first review"},
        )
        assert recorded["recorded"]
        h.world.close_worker(worker)
        original_assignment = h.state(original_goal)["attempts"][-1]["assignment_id"]
        findings = [
            "First finding: the boundary case is not exercised.",
            "Second finding: the sequence branch still accepts a malformed value.",
            "Third finding: the retry path hides the original failure.",
            "Adverse reassessment: the verified correction still fails the boundary case.",
        ]
        history = [
            dict(
                assignment_id=original_assignment,
                goal_id=original_goal,
                evidence=evidence1,
                rejected_commit=commit1,
                findings=findings[0],
                round=1,
                evidence_path=str(cls.root / f"{original_goal}.evidence.json"),
            )
        ]
        route = h.route()
        goals = [original_goal]
        chain = [
            dict(
                goal=original_goal,
                assignment=original_assignment,
                evidence=evidence1,
                commit=commit1,
                history=list(history),
                worker=worker,
            )
        ]
        previous_commit = commit1
        previous_goal = original_goal
        for index in range(1, 4):
            goal = f"standalone-correction-{index:02d}"
            goals.append(goal)
            expires = 6000 - (index - 1) * 1000
            budget = 6500 - (index - 1) * 500
            job, place, intent = cls._standalone_placement(
                goal=goal,
                original_goal=original_goal,
                original_route=route,
                worker=worker,
                rejected_commit=previous_commit,
                original_commit=h.original_commit,
                findings=findings[index - 1],
                title=f"SWE • SYN-2 • Correction {index}",
                history=list(history),
                round_number=index,
                expires_seconds=expires,
                remaining_budget=budget,
                failed_goal_id=previous_goal,
                original_expires_at=deadline,
            )
            if index >= 2:
                data = json.loads(place.read_text())
                data["correction"]["recovery_authorization"]["reason"] = (
                    f"Use the new review evidence to repair remaining defect {index}."
                )
                cls.prior.append(data["correction"]["recovery_authorization"])
                place.write_text(json.dumps(data))
            assert h.deliver(job, place)["status"] == "accepted"
            h.world.process_requests()
            h.finish(worker, f"Correction {index} ready.")
            new_commit = h.commit_file(
                f"standalone-rejected-{index + 1}.txt", f"revision {index + 1}\n"
            )
            assignment_id = h.state(goal)["attempts"][-1]["assignment_id"]
            if index < 3:
                recorded, evidence = h.record(
                    goal,
                    outcome="failed",
                    executor=worker,
                    verifier=str(uuid.uuid4()),
                    evidence={"revision": new_commit, "check": f"review {index + 1}"},
                )
                assert recorded["recorded"]
                h.world.close_worker(worker)
            else:
                recorded, _verified_evidence = h.record(
                    goal,
                    outcome="verified",
                    executor=worker,
                    verifier=str(uuid.uuid4()),
                    evidence={"revision": new_commit, "check": "verified correction"},
                )
                assert recorded["recorded"]
                evidence = cls._reassess(goal, worker, revision=new_commit)
                h.world.close_worker(worker)
            history.append(
                dict(
                    assignment_id=assignment_id,
                    goal_id=goal,
                    evidence=evidence,
                    rejected_commit=new_commit,
                    findings=findings[index],
                    round=index + 1,
                    evidence_path=str(
                        next(
                            path
                            for path in cls.root.glob("*evidence.json")
                            if fixture.sha_file(path) == evidence
                        )
                    ),
                )
            )
            chain.append(
                dict(
                    goal=goal,
                    assignment=assignment_id,
                    evidence=evidence,
                    commit=new_commit,
                    history=list(history),
                    worker=worker,
                )
            )
            previous_commit = new_commit
            previous_goal = goal
        goal = "standalone-recovery-04"
        goals.append(goal)
        job4, place4, intent4 = cls._standalone_placement(
            goal=goal,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=previous_commit,
            original_commit=h.original_commit,
            findings=findings[3],
            title="SWE • SYN-2 • Authorized recovery",
            history=list(history),
            round_number=4,
            expires_seconds=1000,
            remaining_budget=4000,
            failed_goal_id=previous_goal,
            original_expires_at=deadline,
        )
        data = json.loads(place4.read_text())
        data["correction"]["recovery_authorization"]["reason"] = cls.approach
        place4.write_text(json.dumps(data))
        order = json.loads(job4.read_text())
        title, body = order["brief"].split("\n", 1)
        order["brief"] = "\n".join([title, cls.approach, cls.plan, body])
        job4.write_text(json.dumps(order))
        intent4 = data["correction"]
        return dict(
            worker=worker,
            goals=goals,
            history=history,
            chain=chain,
            job4=job4,
            place4=place4,
            intent4=intent4,
            failed_assignment_id=intent4["failed_assignment_id"],
            failed_goal_id=intent4["failed_goal_id"],
            deadline=deadline,
            route=route,
        )

    @classmethod
    def _reassess(cls, goal, worker, *, revision):
        original = cls.root / f"{goal}.evidence.json"
        original_hash = fixture.sha_file(original)
        receipt = json.loads(original.read_text())
        fields = dict(
            assignment_id=receipt["assignment_id"],
            outcome="failed",
            executor=worker,
            verifier=receipt["verifier"],
            original_evidence_hash=original_hash,
        )
        revised = cls.root / f"{goal}-reassessed.evidence.json"
        revised.write_text(
            json.dumps(
                dict(
                    fields,
                    evidence={
                        "revision": revision,
                        "check": "adverse reassessment of the verified correction",
                    },
                )
            )
        )
        request = cls.root / f"{goal}-reassess-result.json"
        request.write_text(
            json.dumps(
                dict(
                    fields,
                    original_evidence_path=str(original),
                    evidence_path=str(revised),
                )
            )
        )
        result = guidance.record(cls.root, request)
        assert result["recorded"]
        return fixture.sha_file(revised)

    def _finish_record(self, goal, worker, *, outcome, evidence, close=True):
        self.h.world.process_requests()
        self.h.finish(worker, "Worker completed the requested turn.")
        recorded, digest = self.h.record(
            goal,
            outcome=outcome,
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence=evidence,
        )
        if close:
            self.h.world.close_worker(worker)
        return recorded, digest

    def _copy_placement(self, name, mutation):
        data = json.loads(self.template["place4"].read_text())
        mutation(data)
        path = self.root / name
        path.write_text(json.dumps(data))
        return path

    def _copy_assignment(self, name, goal=None):
        data = json.loads(self.template["job4"].read_text())
        if goal is not None:
            data["goal_id"] = goal
        path = self.root / name
        path.write_text(json.dumps(data))
        return path

    def _publish(self, job=None, place=None, decision=None):
        with self.operator():
            return standalone.publish(
                self.root,
                self.template["job4"] if job is None else job,
                self.template["place4"] if place is None else place,
                self._decision() if decision is None else decision,
            )

    def test_preflight_publication_dispatch_and_replay(self):
        case = self.template
        job4, place4 = case["job4"], case["place4"]
        missing = delivery.preflight(self.root, BINDING_SWE, job4, place4)
        self.assertEqual(missing["status"], "held")
        self.assertEqual(missing["reason"], "standalone_disposition_required")
        decision = self._decision()
        with self.operator():
            digest = standalone.publish(self.root, job4, place4, decision)
            self.assertEqual(
                standalone.publish(self.root, job4, place4, decision), digest
            )
            readback = standalone.read(self.root, case["failed_assignment_id"])
        self.assertEqual(readback["digest"], digest)
        self.assertEqual(readback["record"]["approach"], self.approach)
        self.assertEqual(readback["record"]["verification_plan"], self.plan)
        self.assertEqual(
            readback["record"]["failed_assignment_id"], case["failed_assignment_id"]
        )
        ready = delivery.preflight(self.root, BINDING_SWE, job4, place4)
        self.assertEqual(ready["status"], "ready", ready)
        before = len(self.h.world.requests())
        receipt = self.h.deliver(job4, place4)
        self.assertEqual(receipt["status"], "accepted")
        self.assertGreater(len(self.h.world.requests()), before)
        self.assertEqual(self._publish(decision=decision), digest)
        for goal in case["goals"]:
            self.assertNotIn("delivery", self.h.state(goal))
        state = self.h.state("standalone-recovery-04")
        self.assertEqual(
            state["correction_proof"]["standalone_disposition"]["sha256"], digest
        )
        self.assertEqual(
            state["correction_proof"]["strategy_sha256"],
            standalone._strategy(self.approach),
        )
        self.assertEqual(state["attempts"][-1]["agent_id"], case["worker"])
        self.assertIsNone(state["attempts"][-1]["writer_epic"])
        self.assertNotIn("delivery", state)
        labels = self.h.world.agents[case["worker"]]["labels"]
        self.assertEqual(labels["task"], "SYN-2")
        self.assertNotIn("epic", labels)
        orders_before = sum(
            message["kind"] == "order"
            for message in self.h.world.agents[case["worker"]]["messages"]
        )
        replay = self.h.deliver(job4, place4)
        self.assertEqual(replay["status"], "accepted")
        self.assertEqual(
            sum(
                message["kind"] == "order"
                for message in self.h.world.agents[case["worker"]]["messages"]
            ),
            orders_before,
        )
        recorded, _ = self._finish_record(
            "standalone-recovery-04",
            case["worker"],
            outcome="verified",
            evidence={"check": "verified recovery"},
        )
        self.assertTrue(recorded["recorded"])
        with self.operator():
            with self.assertRaises(delivery.Hold) as used:
                standalone.revoke(self.root, case["failed_assignment_id"])
        self.assertEqual(used.exception.fact["reason"], "standalone_disposition_used")

    def test_operator_publication_boundary_and_non_standalone_refused(self):
        case = self.template
        with self.assertRaises(delivery.Hold) as error:
            standalone.publish(
                self.root, case["job4"], case["place4"], self._decision()
            )
        self.assertEqual(error.exception.fact["reason"], "operator_required")
        epic = self._copy_placement(
            "epic.placement.json",
            lambda data: (
                data.pop("ticket_topic", None),
                data.__setitem__("epic", "SYN-1"),
            ),
        )
        with self.operator():
            with self.assertRaises(delivery.Hold) as error:
                standalone.publish(self.root, case["job4"], epic, self._decision())
        self.assertEqual(error.exception.fact["reason"], "standalone_required")

    def test_conflicting_invalid_and_revoked_decisions(self):
        case = self.template
        decision = self._decision()
        digest = self._publish(decision=decision)
        with self.operator():
            with self.assertRaises(delivery.Hold) as conflict:
                standalone.publish(
                    self.root,
                    case["job4"],
                    case["place4"],
                    self._decision(approach=self.approach + " Different."),
                )
        self.assertEqual(
            conflict.exception.fact["reason"], "standalone_disposition_conflict"
        )
        path = standalone._path(self.h.project, case["failed_assignment_id"])
        with self.operator():
            revoked = standalone.revoke(self.root, case["failed_assignment_id"])
        self.assertTrue(revoked["revoked"])
        self.assertFalse(path.exists())
        self.assertEqual(
            delivery.preflight(self.root, BINDING_SWE, case["job4"], case["place4"])[
                "reason"
            ],
            "standalone_disposition_required",
        )
        self.assertEqual(self._publish(decision=decision), digest)
        path.chmod(0o644)
        rejected = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(rejected["reason"], "standalone_disposition_invalid")
        path.chmod(0o600)
        path.write_text("{")
        rejected = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(rejected["reason"], "standalone_disposition_invalid")

    def test_fresh_evidence_and_changed_approach_are_required(self):
        case = self.template
        duplicate = self._copy_placement(
            "duplicate.placement.json",
            lambda data: data["correction"]["rejection_history"][0].__setitem__(
                "evidence", data["correction"]["rejection_history"][-1]["evidence"]
            ),
        )
        with self.operator():
            with self.assertRaisesRegex(ValueError, "fresh independent evidence"):
                standalone.publish(self.root, case["job4"], duplicate, self._decision())
        findings = case["history"][0]["findings"]
        same_findings = self._copy_placement(
            "same-findings.placement.json",
            lambda data: data["correction"]["recovery_authorization"].__setitem__(
                "reason", findings
            ),
        )
        with self.operator():
            with self.assertRaisesRegex(ValueError, "change the recovery strategy"):
                standalone.publish(
                    self.root,
                    case["job4"],
                    same_findings,
                    self._decision(approach=findings),
                )
        with guidance._history(self.h.project) as db:
            row = db.execute(
                "SELECT body FROM dispatch WHERE goal=?", ("standalone-correction-02",)
            ).fetchone()
            state = json.loads(row[0])
            state["correction_proof"]["strategy_sha256"] = standalone._strategy(
                self.approach
            )
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state), "standalone-correction-02"),
            )
        with self.operator():
            with self.assertRaisesRegex(ValueError, "change the recovery strategy"):
                standalone.publish(
                    self.root, case["job4"], case["place4"], self._decision()
                )

    def test_expiry_and_stale_authority(self):
        case = self.template
        self._publish(decision=self._decision(expires_after=60))
        future = datetime.now(timezone.utc).replace(microsecond=0) + fixture.timedelta(
            seconds=200
        )

        class Clock(datetime):
            @classmethod
            def now(cls, tz):
                return future

        with patch.object(standalone, "datetime", Clock):
            result = delivery.preflight(
                self.root, BINDING_SWE, case["job4"], case["place4"]
            )
        self.assertEqual(result["reason"], "standalone_disposition_expired")
        with self.operator():
            revoked = standalone.revoke(self.root, case["failed_assignment_id"])
        self.assertTrue(revoked["revoked"])
        self._publish()
        tooling = self.h.config / "tooling.yml"
        tooling.write_text(
            "direct_delivery:\n"
            "  roles: {team/example/implement: SWE, team/example/make: DEV}\n"
            "  watch_bindings: [team/example/make]\n"
            "  slot_roles: {implement: SWE}\n"
            "  modes: {claude: auto-review, codex: auto-review, opencode: build}\n"
        )
        result = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(result["reason"], "standalone_stale_authority")

    def test_pause_pending_effect_and_stop_are_refused(self):
        case = self.template
        self._publish()
        with guidance._history(self.h.project) as db:
            row = db.execute(
                "SELECT body FROM dispatch WHERE goal=?", ("standalone-correction-03",)
            ).fetchone()
            state = json.loads(row[0])
            state["review_paused"] = True
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state), "standalone-correction-03"),
            )
        result = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(result["reason"], "standalone_paused")
        with guidance._history(self.h.project) as db:
            state["review_paused"] = False
            state["phase"] = "sending"
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state), "standalone-correction-03"),
            )
        result = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(result["reason"], "standalone_pending_effects")
        with guidance._history(self.h.project) as db:
            state["phase"] = "accepted"
            # A retired queue entry is normal. A missing watch commitment is not.
            state["recovery"].pop("watch")
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state), "standalone-correction-03"),
            )
            db.execute(
                "DELETE FROM supervised WHERE goal=?", ("standalone-correction-03",)
            )
        result = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(result["reason"], "standalone_stale_authority")

    def test_cross_ticket_isolation_and_conflicting_slot(self):
        case = self.template
        self._publish()
        with guidance._history(self.h.project) as db:
            db.execute(
                "INSERT INTO dispatch VALUES (?,?,?)",
                (
                    "other-ticket-goal",
                    1,
                    json.dumps(
                        dict(
                            phase="accepted",
                            slot=guidance._hash(["p", "other-workspace"]),
                            attempts=[],
                            correction_proof={},
                        )
                    ),
                ),
            )
        ready = delivery.preflight(self.root, BINDING_SWE, case["job4"], case["place4"])
        self.assertEqual(ready["status"], "ready", ready)
        with guidance._history(self.h.project) as db:
            db.execute(
                "INSERT INTO dispatch VALUES (?,?,?)",
                (
                    "same-slot-goal",
                    1,
                    json.dumps(
                        dict(
                            phase="accepted",
                            slot=guidance._hash(["p", "w"]),
                            attempts=[],
                            correction_proof={},
                        )
                    ),
                ),
            )
        held = delivery.preflight(self.root, BINDING_SWE, case["job4"], case["place4"])
        self.assertEqual(held["reason"], "standalone_ambiguous_state")
        changed = self._copy_placement(
            "changed-ticket.placement.json",
            lambda data: data.__setitem__("ticket_topic", "Other checks"),
        )
        with guidance._history(self.h.project) as db:
            db.execute("DELETE FROM dispatch WHERE goal='same-slot-goal'")
        result = delivery.preflight(self.root, BINDING_SWE, case["job4"], changed)
        self.assertEqual(result["reason"], "standalone_disposition_mismatch")

    def test_changed_grant_and_unproved_history(self):
        with self.assertRaises(delivery.Hold):
            self._publish(decision=dict(self._decision(), prior_authorizations=[]))
        self._publish()
        self.h.world.grant = "different-grant"
        with self.assertRaises(ValueError):
            self.h.deliver(self.template["job4"], self.template["place4"])
        self.assertFalse(d._has_reservation(self.h.project, self.template["goals"][-1]))

    def test_decision_expires_during_final_subscription(self):
        case = self.template
        self._publish(decision=self._decision(expires_after=300))
        original = datetime.now(timezone.utc)
        subscribed = False

        def orders():
            return [
                m
                for m in self.h.world.agents[case["worker"]]["messages"]
                if m["kind"] == "order"
            ]

        before = len(orders())

        class Clock(datetime):
            @classmethod
            def now(cls, tz):
                return original + fixture.timedelta(seconds=350 if subscribed else 0)

        def advance(*args, **kwargs):
            nonlocal subscribed
            subscribed = True
            return True

        with (
            patch.object(standalone, "datetime", Clock),
            patch.object(d.follow, "subscribe", advance),
        ):
            with self.assertRaises(ValueError):
                self.h.deliver(case["job4"], case["place4"])
        self.h.world.process_requests()
        self.assertTrue(subscribed)
        self.assertEqual(len(orders()), before)
        self.assertNotEqual(self.h.state(case["goals"][-1]).get("phase"), "accepted")

    def test_immutable_prior_findings(self):
        prior = self._copy_placement(
            "changed-history.json",
            lambda data: data["correction"]["rejection_history"][0].update(
                findings="Different previous findings."
            ),
        )
        with self.assertRaisesRegex(delivery.Hold, "history proof changed"):
            self._publish(place=prior)

    def test_final_subscription_requires_unchanged_evidence(self):
        case = self.template
        self._publish()
        receipt = Path(case["intent4"]["evidence_path"])
        original = receipt.read_bytes()

        def orders():
            return sum(
                m["kind"] == "order"
                for m in self.h.world.agents[case["worker"]]["messages"]
            )

        before = orders()

        def change(*args, **kwargs):
            receipt.write_bytes(b"{}")
            return True

        try:
            with (
                patch.object(d.follow, "subscribe", change),
                self.assertRaises(ValueError),
            ):
                self.h.deliver(case["job4"], case["place4"])
            self.assertEqual(receipt.read_bytes(), b"{}")
            self.h.world.process_requests()
            self.assertEqual(orders(), before)
            self.assertNotEqual(
                self.h.state(case["goals"][-1]).get("phase"), "accepted"
            )
        finally:
            receipt.write_bytes(original)

    def test_same_goal_and_one_use(self):
        case = self.template
        self._publish()
        self.h.deliver(case["job4"], case["place4"])
        state = self.h.state("standalone-recovery-04")
        with guidance._history(self.h.project) as db:

            def check(goal):
                d.standalone.fence(db, goal, state, project=self.h.project, watch=None)

            check("standalone-recovery-04")
            with self.assertRaisesRegex(delivery.Hold, "already used"):
                check("other-goal")

    def test_retired_watches_with_progress(self):
        with self.operator():
            d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda: self.h.world.grant,
                watch_grant=lambda *_: self.h.world.grant,
            )
        with guidance._history(self.h.project) as db:
            self.assertFalse(db.execute("SELECT * FROM supervised").fetchall())
        self._publish()
        case = self.template
        self.assertEqual(
            self.h.deliver(case["job4"], case["place4"])["status"], "accepted"
        )
        f = self.h.cwd / "progress"
        f.write_text("progress")
        try:
            self.assertEqual(
                self.h.deliver(case["job4"], case["place4"])["status"], "accepted"
            )
        finally:
            f.unlink()

    def test_different_brief_and_prior_approach(self):
        case = self.template
        reason = self.prior[-1]["reason"].upper()
        shifted = self._copy_placement(
            "repeat.json",
            lambda p: p["correction"]["recovery_authorization"].update(reason=reason),
        )
        with self.assertRaisesRegex(delivery.Hold, "change the recovery strategy"):
            self._publish(place=shifted, decision=self._decision(approach=reason))
        self._publish()
        updated = self._copy_assignment("changed.json")
        value = json.loads(updated.read_text())
        value["brief"] = value["brief"].replace("\n", "\nExtra task.\n", 1)
        updated.write_text(json.dumps(value))
        result = delivery.preflight(self.root, BINDING_SWE, updated, case["place4"])
        self.assertEqual(result["reason"], "standalone_disposition_mismatch")

    def test_withdrawal_before_first_reservation(self):
        self._publish()
        case = self.template
        saved = d._save

        def save(project, goal, state, phase, **kwargs):
            if phase == "placing":
                with self.operator():
                    standalone.revoke(self.root, case["failed_assignment_id"])
            return saved(project, goal, state, phase, **kwargs)

        with patch.object(d, "_save", save), self.assertRaises(ValueError):
            self.h.deliver(case["job4"], case["place4"])
        self.assertFalse(d._has_reservation(self.h.project, case["goals"][-1]))

    def test_reserved_route_retry_across_pack_revision(self):
        import shutil
        from unittest.mock import Mock
        from kontor_fleet.project import Project

        c = self.template
        digest = self._publish()
        h = self.h
        goal = c["goals"][-1]
        pins = []
        for ch in "ab":
            folder = self.root / "history" / (ch * 64)
            shutil.copytree(h.config, folder / "orchestration")
            (folder / "orchestration/workflow-pack.yml").write_text(
                "repository: example/pack\nrevision: " + ch * 40 + "\n"
            )
            pins.append(folder)
        previous, active = pins
        project = Mock(history=previous.parent)
        project.selected.return_value = active
        project.retained.side_effect = lambda name: active.parent / name

        def deliver(pin):
            with patch.object(h, "root", pin):
                return h.deliver(c["job4"], c["place4"])

        original = d.dispatch

        def refused(*a, **kw):
            def check(*args):
                if d._has_reservation(h.project, goal):
                    raise ValueError("Expired proposal after reservation")

            return original(*a[:7], check, **kw)

        def count():
            return sum(
                m["kind"] == "order" for m in h.world.agents[c["worker"]]["messages"]
            )

        before = count()
        with (
            patch.object(d, "dispatch", refused),
            self.assertRaisesRegex(ValueError, "Expired proposal"),
        ):
            deliver(previous)
        prior = h.state(goal)
        self.assertEqual(prior["phase"], "placing")
        self.assertNotIn("ready_id", prior["attempts"][0])
        with patch.object(Project, "snapshot_owner", return_value=project):
            changed = active / "orchestration/other.yml"
            changed.write_text("new: true\n")
            with self.assertRaises(ValueError):
                deliver(active)
            changed.unlink()
            self.assertEqual(h.state(goal), prior)
            self.assertEqual(count(), before)
            self.assertEqual(deliver(active)["status"], "accepted")
        current = h.state(goal)
        self.assertEqual(
            current["placement_pins"],
            [
                dict(
                    pin=previous.name, scope=prior["scope"], watch=prior["watch_intent"]
                )
            ],
        )
        for key in (
            "slot",
            "correction_message_id",
            "correction_order_message_id",
            "correction_proof",
        ):
            self.assertEqual(prior[key], current[key])
        for key in ("nonce", "agent_id", "assignment_id"):
            self.assertEqual(prior["attempts"][0][key], current["attempts"][0][key])
        self.assertEqual(
            current["correction_proof"]["standalone_disposition"]["sha256"], digest
        )
        self.assertEqual(count(), before + 1)

    def test_post_readiness_placement_cannot_change_pin(self):
        from kontor_fleet.project import Project

        watch = dict(grant="active", parent_proof="owner", config=str(self.root))
        state = dict(
            phase="placing",
            attempts=[
                dict(
                    correction=dict(
                        explicit=True, message_id="probe", order_message_id="work"
                    ),
                    unissued=dict(ready_id="probe", history="retained"),
                )
            ],
            correction_message_id="probe",
            correction_order_message_id="work",
            correction_proof=dict(standalone_disposition=dict(sha256="a" * 64)),
        )
        before = deepcopy(state)
        with patch.object(Project, "snapshot_owner") as lookup:
            self.assertIsNone(
                standalone.placement_pin(state, watch, self.root, lambda p: "unused")
            )
            lookup.assert_not_called()
        self.assertEqual(state, before)

    def test_only_pack_revision_may_change(self):
        key = Path("orchestration/workflow-pack.yml")

        def pin(ch):
            return b"repository: example/pack\nrevision: " + ch * 40 + b"\n"

        old = {key: pin(b"a")}
        self.assertTrue(standalone._pack_revision_only(old, {key: pin(b"b")}))
        for changed in (
            {},
            old,
            {key: pin(b"!")},
            {key: pin(b"b") * 2},
            {key: pin(b"b").replace(b"example", b"other")},
        ):
            with self.subTest(changed=changed):
                self.assertFalse(standalone._pack_revision_only(old, changed))

    def test_interrupted_dispatch_replay_keeps_same_disposition(self):
        case = self.template
        digest = self._publish()
        with patch.object(d, "_send_ready", side_effect=RuntimeError("lost readiness")):
            with self.assertRaises(RuntimeError):
                self.h.deliver(case["job4"], case["place4"])
        receipt = self.h.deliver(case["job4"], case["place4"])
        self.assertEqual(receipt["status"], "accepted")
        state = self.h.state("standalone-recovery-04")
        self.assertEqual(
            state["correction_proof"]["standalone_disposition"]["sha256"], digest
        )

    def test_real_dispatch_refuses_missing_disposition_before_pin(self):
        case = self.template
        with self.assertRaises(ValueError) as error:
            self.h.deliver(case["job4"], case["place4"])
        self.assertIn("standalone_disposition_required", str(error.exception))
        with guidance._history(self.h.project) as db:
            self.assertIsNone(
                db.execute(
                    "SELECT 1 FROM dispatch WHERE goal=?", ("standalone-recovery-04",)
                ).fetchone()
            )
            self.assertIsNone(
                db.execute(
                    "SELECT 1 FROM pins WHERE goal_id=?", ("standalone-recovery-04",)
                ).fetchone()
            )

    def test_epic_fourth_rejection_behavior_is_unchanged(self):
        case = self.template
        data = json.loads(case["place4"].read_text())
        data.pop("ticket_topic", None)
        data["epic"] = "SYN-1"
        place = self.root / "epic-fourth.placement.json"
        place.write_text(json.dumps(data))
        fields = guidance._fields(case["job4"], guidance._ASSIGNMENT)
        intent = json.loads(place.read_text())["correction"]
        with self.assertRaises(d.DispatchError) as error:
            d._correction_validate(
                intent,
                fields=fields,
                place=json.loads(place.read_text()),
                path=self.root,
                binding=BINDING_SWE,
                owner=LEAD,
                bundle_role="SWE",
                policy_hash=self.h.policy_hash,
            )
        self.assertIn("No further correction", str(error.exception))
        self.assertIn("operator", str(error.exception))
        self.assertIn("recommendation", str(error.exception))

    def test_decision_shape_ceiling_and_mismatched_approach_are_refused(self):
        case = self.template
        path = standalone._path(self.h.project, case["failed_assignment_id"])
        good = self._decision()
        variants = []
        for key in ("authorization", "approach", "verification_plan", "expires_at"):
            bad = dict(good)
            del bad[key]
            variants.append(bad)
        variants.extend(
            [
                dict(good, extra="not allowed"),
                dict(good, authorization="short"),
                dict(good, approach=" \n "),
                dict(good, verification_plan=""),
                dict(good, expires_at="2030-01-01 00:00:00"),
                dict(good, expires_at=fixture.utc_after(9000)),
                dict(good, approach="bad\x00approach"),
            ]
        )
        with self.operator():
            for decision in variants:
                with self.assertRaises(delivery.Hold) as error:
                    standalone.publish(
                        self.root, case["job4"], case["place4"], decision
                    )
                self.assertEqual(
                    error.exception.fact["reason"], "standalone_disposition_invalid"
                )
        mismatched = self._copy_placement(
            "mismatched-approach.placement.json",
            lambda data: data["correction"]["recovery_authorization"].__setitem__(
                "reason", self.approach + " A different repair."
            ),
        )
        with self.operator():
            with self.assertRaises(delivery.Hold) as error:
                standalone.publish(
                    self.root, case["job4"], mismatched, self._decision()
                )
        self.assertEqual(
            error.exception.fact["reason"], "standalone_disposition_mismatch"
        )
        self.assertFalse(path.exists())

    def test_changed_owner_stale_policy_and_changed_prior_owner_are_refused(self):
        case = self.template
        self._publish()
        with patch.dict(os.environ, {"PASEO_AGENT_ID": lead.LEAD_OTHER}):
            with self.assertRaises(ValueError) as error:
                self.h.deliver(case["job4"], case["place4"])
        self.assertIn(
            "Correction prior owner does not match the live parent.",
            str(error.exception),
        )
        with guidance._history(self.h.project) as db:
            self.assertIsNone(
                db.execute(
                    "SELECT 1 FROM dispatch WHERE goal=?", ("standalone-recovery-04",)
                ).fetchone()
            )
        changed = self._copy_placement(
            "changed-owner.placement.json",
            lambda data: data["correction"].__setitem__(
                "prior_owner", str(uuid.uuid4())
            ),
        )
        rejected = delivery.preflight(self.root, BINDING_SWE, case["job4"], changed)
        self.assertEqual(rejected["reason"], "standalone_disposition_mismatch")
        fleet = self.h.config / "fleet.yml"
        fleet.write_bytes(fleet.read_bytes() + b"# stale policy\n")
        rejected = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(rejected["reason"], "standalone_stale_authority")

    def test_stopped_grant_and_pending_continuation_are_refused(self):
        case = self.template
        self._publish()
        with guidance._history(self.h.project) as db:
            original = db.execute(
                "SELECT request FROM supervised WHERE goal=?",
                ("standalone-correction-03",),
            ).fetchone()[0]
            request = json.loads(original)
            request["grant"] = "stopped-grant"
            db.execute(
                "UPDATE supervised SET request=? WHERE goal=?",
                (json.dumps(request), "standalone-correction-03"),
            )
        result = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(result["reason"], "standalone_stale_authority")
        with guidance._history(self.h.project) as db:
            db.execute(
                "UPDATE supervised SET request=? WHERE goal=?",
                (original, "standalone-correction-03"),
            )
            original_body = db.execute(
                "SELECT body FROM dispatch WHERE goal=?",
                ("standalone-correction-03",),
            ).fetchone()[0]
            state = json.loads(original_body)
            state["recovery"] = {
                "attempts": [{"accepted_id": "known"}, {"resume": "pending"}]
            }
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (json.dumps(state), "standalone-correction-03"),
            )
        result = delivery.preflight(
            self.root, BINDING_SWE, case["job4"], case["place4"]
        )
        self.assertEqual(result["reason"], "standalone_pending_effects")
        with guidance._history(self.h.project) as db:
            db.execute(
                "UPDATE dispatch SET body=? WHERE goal=?",
                (original_body, "standalone-correction-03"),
            )

    def test_preflight_validates_correction_assignment_like_dispatch(self):
        case = self.template
        self._publish()
        data = json.loads(case["job4"].read_text())
        data["brief"] = (
            "SWE • SYN-2 • Authorized recovery\nMissing required findings and revision."
        )
        assignment = self.root / "incomplete.assignment.json"
        assignment.write_text(json.dumps(data))
        rejected = delivery.preflight(
            self.root, BINDING_SWE, assignment, case["place4"]
        )
        self.assertEqual(rejected["reason"], "standalone_disposition_mismatch")

    def test_original_worker_cannot_be_replaced_or_auto_selected(self):
        case = self.template
        for worker in ("auto", str(uuid.uuid4())):
            replacement = self._copy_placement(
                f"replacement-{worker[:8]}.placement.json",
                lambda data, worker=worker: data["correction"][
                    "recovery_authorization"
                ].__setitem__("worker", worker),
            )
            with self.operator():
                with self.assertRaisesRegex(
                    ValueError, "Standalone recovery must keep the original engineer."
                ):
                    standalone.publish(
                        self.root, case["job4"], replacement, self._decision()
                    )

    def test_preflight_disposition_is_checked_before_other_reconciliation(self):
        case = self.template
        with patch.object(
            reconciliation,
            "inspect",
            return_value={
                "status": "held",
                "reason": "bounded_continuation_required",
                "action": "Reconcile unrelated work.",
            },
        ):
            result = delivery.preflight(
                self.root, BINDING_SWE, case["job4"], case["place4"]
            )
        self.assertEqual(result["reason"], "standalone_disposition_required")

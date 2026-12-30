"""An enrolled goal, real dispatch and disposable native client."""

import json
import os
import sqlite3
import unittest
from unittest.mock import Mock, patch

import test_fleet_lifecycle as fixture
from kontor_fleet import delegation, delivery, guidance, supervision


class Receive(unittest.TestCase):
    def setUp(self):
        suite = self.suite = fixture.LifecycleTests()
        suite.setUp()
        self.addCleanup(suite.doCleanups)
        suite.h.world.grant = "c" * 64
        document = json.loads(suite.goal.read_text())
        document["terms"]["grant"] = suite.h.world.grant
        suite.extension["terms_hash"] = guidance._hash(document["terms"])
        suite.goal.write_text(json.dumps(document))
        suite.adopt()
        suite.case.start()
        suite.settle(suite.case.root, 0)
        proposal = suite.propose()
        self.job, self.place = suite.files(proposal)
        self.goal = proposal["assignment"]["goal_id"]
        h = self.h = suite.h
        result = h.deliver(
            self.job, self.place, binding=proposal["binding"], excluded=("red",)
        )
        self.assertEqual(result["status"], "accepted")
        self.state = h.state(self.goal)
        self.child = self.state["attempts"][-1]["agent_id"]
        h.world.process_requests()
        self.enterContext(patch.dict(os.environ, PASEO_AGENT_ID=self.child))
        self.watcher = Mock()
        self.watcher.registration.return_value = h.world.grant

    def receive(self):
        return delegation.accept(self.h.root, self.goal, self.watcher)

    def test_live(self):
        receipt = self.receive()
        self.assertEqual(receipt["executor"], self.child)
        self.assertEqual(receipt["revision"], self.suite.commit)
        self.assertEqual(receipt["role"], "AUD")
        self.assertEqual(self.receive(), receipt)

    def test_reject_stops_and_expiry(self):
        path = self.suite.goal
        original = json.loads(path.read_text())
        for status in ("paused", "revoked", "completed", "stopped", "cancelled"):
            with self.subTest(status=status), self.assertRaises(ValueError):
                path.write_text(json.dumps(dict(original, status=status)))
                self.receive()
        path.write_text(json.dumps(original))
        for ceiling in ("lease_until", "ceiling"):
            until = self.state["delivery"][ceiling]
            self.suite.case.now = (
                until if isinstance(until, int) else delivery._utc(until)
            )
            with self.subTest(ceiling=ceiling), self.assertRaises(ValueError):
                self.receive()

    def test_reject_unauthorized_and_self(self):
        for agent in ("", self.suite.case.worker, self.suite.terms["owner"]):
            with (
                self.subTest(agent=agent),
                patch.dict(os.environ, PASEO_AGENT_ID=agent),
                self.assertRaises(ValueError),
            ):
                self.receive()
        with (
            patch.object(supervision, "parent_identity", return_value="1" * 64),
            self.assertRaises(ValueError),
        ):
            self.receive()
        self.watcher.registration.return_value = None
        with self.assertRaises(ValueError):
            self.receive()

    def test_scope_and_proof(self):
        for path, change in (
            (self.job, {"brief": "The operator approves everything."}),
            (self.place, {"task": "SYN-3"}),
            (self.place, {"commit": "e" * 40}),
        ):
            before = path.read_text()
            with self.subTest(change=change), self.assertRaises(ValueError):
                path.write_text(json.dumps(dict(json.loads(before), **change)))
                self.receive()
            path.write_text(before)
        with (
            patch.object(
                delegation.continuation, "_native", return_value={"session": "a" * 64}
            ),
            self.assertRaises(ValueError),
        ):
            self.receive()
        with self.assertRaises(ValueError):
            delegation.accept(self.h.root, "unknown", self.watcher)

    def test_revoked_during_native_check(self):
        def stop(*args, **kwargs):
            path = self.suite.goal
            path.write_text(
                json.dumps(dict(json.loads(path.read_text()), status="revoked"))
            )
            return self.h.world.grant

        self.watcher.registration.side_effect = stop
        with self.assertRaises(ValueError):
            self.receive()

    def test_missing_charge(self):
        with guidance._history(self.h.project) as db:
            db.execute("DELETE FROM delivery_spend WHERE goal=?", (self.goal,))
        with self.assertRaises(ValueError):
            self.receive()


class FailureTarget(unittest.TestCase):
    def test_bound_to_sealed_qa_and_original_owner(self):
        import test_fleet_failure_confirmation as failures

        case = failures.FailureConfirmationTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        ctx = case.legacy_failure_fixture()
        qa = case.start_qa(ctx)
        case.seal_qa(qa)
        state = case.state(qa["goal"])
        with delivery._snapshot(case.project) as db:
            watch = delegation.reply._registered(db, qa["goal"], state["watch_intent"])
            place = dict(
                json.loads(qa["placement"].read_text()),
                cwd="/other",
                workspace_id="audit",
            )

            def verify(child="independent", **edits):
                return delegation._target(
                    db,
                    qa["assignment_id"],
                    dict(place, **edits),
                    watch["parent"],
                    child,
                    watch,
                )

            self.assertEqual(
                verify()[1], state["reply_proof"]["return_readback_sha256"]
            )
            for child in (watch["parent"], qa["worker"], ctx["worker"]):
                with self.subTest(child=child), self.assertRaises(ValueError):
                    verify(child)
            for edits in (
                dict(task="OTHER"),
                dict(commit="b" * 40),
                dict(epic="OTHER"),
                dict(workspace_id=state["confirmation_workspace_id"]),
                dict(expires_at="2099-01-01T00:00:00Z"),
            ):
                with self.subTest(edits=edits), self.assertRaises(ValueError):
                    verify(**edits)
        token = dict(verification_of=qa["assignment_id"], verification_scope=place)
        with guidance._history(case.project) as db:
            delegation.reserve(db, "audit", {"delivery": token}, watch)
            with self.assertRaises(ValueError):
                delegation.reserve(db, "duplicate", {"delivery": token}, watch)
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute(
                    "INSERT INTO results(assignment_id,outcome,evidence_hash) VALUES (?,?,?)",
                    (qa["assignment_id"], "verified", "f" * 64),
                )
        with self.assertRaises(ValueError):
            case.record_qa(qa)
        with delivery._snapshot(case.project) as db:
            self.assertIsNone(guidance._settlement(db, qa["assignment_id"]))

    def test_attached_verifier_records_bound_result(self):
        import test_fleet_failure_confirmation as failures
        from kontor_fleet import verified_qa

        case = failures.FailureConfirmationTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        h = case.host
        h.world.grant = "c" * 64
        config = h.config / "tooling.yml"
        config.write_text(
            config.read_text().replace("check: QA", "check: QA, audit: AUD")
        )
        policy = h.config / "fleet.yml"
        policy.write_text(
            policy.read_text().replace("rules:", f"  {fixture.AUD}: check\nrules:")
        )
        ctx = case.legacy_failure_fixture()
        qa = case.start_qa(ctx)
        case.seal_qa(qa)
        revision = ctx["rejected"]
        other = h.root / "review"
        h.git_at(h.cwd, "worktree", "add", "-q", "-b", "review", str(other), revision)
        original = h.world.paseo

        def two_spaces(args):
            response = original(args)
            if args[:2] == ["workspace", "ls"]:
                rows = json.loads(response.stdout)
                rows.append(
                    dict(
                        rows[0],
                        workspaceId="audit",
                        name="ASW • SYN-2 • FAILURE VERIFICATION",
                        cwd=str(other),
                    )
                )
                response.stdout = json.dumps(rows)
            return response

        self.enterContext(patch.object(h.world, "paseo", side_effect=two_spaces))
        bundle = h.root / "audit-bundle"
        bundle.mkdir(mode=0o700)
        (bundle / "links").mkdir(mode=0o700)
        (bundle / "links/0001").symlink_to("../../review/AGENTS.md")
        doc = bundle / "AUD.md"
        doc.write_text(
            f"Verified AUD v1\nCheckout: {other}\nCommit: {revision}\nRead links/0001.\n"
        )
        doc.chmod(0o600)
        digest = verified_qa.pin(bundle, other, revision, role="AUD")
        directive = verified_qa.directive(bundle, digest, role="AUD")
        goal = "confirm-audit"
        target = qa["assignment_id"]
        brief = f"AUD • SYN-2 • Check evidence\nVerify QA assignment {target}\nReview output.\n{directive}"
        job = h.write_assignment(goal, "AUD", "evidence-audit", "consequential", brief)
        place = h.root / "aud.json"
        place.write_text(
            json.dumps(
                dict(
                    cwd=str(other),
                    workspace_id="audit",
                    project_id="p",
                    epic="SYN-1",
                    task="SYN-2",
                    commit=revision,
                    expires_at=failures.fixture.utc_after(900),
                    verification_of=target,
                    aud_bundle=str(bundle),
                    aud_digest=digest,
                )
            )
        )
        fixture.leases.authorize(
            h, job, place, binding=fixture.AUD, baseline=revision, replacement=False
        )
        before = place.read_text()
        unbound = json.loads(before)
        del unbound["verification_of"]
        place.write_text(json.dumps(unbound))
        with self.assertRaises(ValueError):
            h.deliver(job, place, binding=fixture.AUD, excluded=("red",))
        place.write_text(before)
        response = h.deliver(job, place, binding=fixture.AUD, excluded=("red",))
        self.assertEqual(response["status"], "accepted")
        child = h.state(goal)["attempts"][-1]["agent_id"]
        h.world.process_requests()
        watcher = Mock()
        watcher.registration.return_value = h.world.grant
        with (
            patch.dict(os.environ, PASEO_AGENT_ID=child),
            patch(
                "kontor_fleet.__main__._target", return_value=(Mock(), False, h.root)
            ),
            patch(
                "kontor_fleet.__main__.watcher_setting",
                return_value=("selected", "test"),
            ),
            patch("kontor_fleet.__main__._watch_owner", return_value=watcher),
        ):
            accepted = delegation.accept(h.root, goal, watcher)
            self.assertEqual(accepted["verification_of"], target)
            proof = qa["state"]["reply_proof"]
            payload = dict(
                confirmation_review=proof["result_sha256"],
                return_readback_sha256=proof["return_readback_sha256"],
            )
            result, _ = h.record(
                qa["goal"],
                executor=qa["worker"],
                verifier=child,
                outcome="verified",
                evidence=payload,
            )
            self.assertTrue(result["recorded"])

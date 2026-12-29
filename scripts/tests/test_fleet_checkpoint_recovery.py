"""Historical provenance is supplementary. It never issues an execution grant."""
import hashlib
import json
import sqlite3
import subprocess
import unittest
from unittest.mock import patch

from test_fleet_delivery import authorize, fixture
from kontor_fleet import delivery, dispatch, guidance


def sha(data):
    return hashlib.sha256(data).hexdigest()


class CheckpointRecovery(unittest.TestCase):
    def setUp(self):
        h = self.host = fixture.SupervisedCorrectionTests()
        h.setUp()
        self.addCleanup(h.doCleanups)
        self.enterContext(patch.object(dispatch.follow, "subscribe", return_value=True))
        self.enterContext(patch.object(dispatch.reply, "wait", return_value=None))
        write, record = h.write_assignment, h.record_failed_guidance

        def legacy(goal, role, operation, risk, brief):
            if goal == "old":
                brief = brief.split("\nBaseline:")[0]
            return write(goal, role, operation, risk, brief)

        def failure(goal, **kw):
            kw["evidence"] = {"artifacts": [kw["evidence"]["revision"], h.original_commit]}
            return record(goal, **kw)

        with patch.object(h, "write_assignment", side_effect=legacy), patch.object(
                h, "record_failed_guidance", side_effect=failure):
            c = self.case = h.make_native_case(original_goal="old", correction_goal="initial", hints=())
        current = h.commit_file("partial", "partial correction")
        self.git("config", "remote.origin.url", "local:fixture")
        self.job, self.place, intent = h.native_bundle_and_intent(
            goal="fresh", original_goal="old", original_route=c["route"], worker=c["worker"],
            rejected_commit=current, original_commit=h.original_commit,
            findings="Repair " + c["rejected"], title="SWE • SYN-2 • Correct findings",
            history=c["history"], message_id=c["message_id"])
        self.review = h.root / "review.json"
        p = json.loads(self.place.read_text())
        receipt = json.loads((h.root / "old.failed-evidence.json").read_text())
        order = c["failed"]["prepared"]["prompt"].encode()
        report = b"Confirmed original rejection and verified partial correction."
        for name, data in (("report.md", report), ("order.txt", order)):
            path = h.root / name
            path.write_bytes(data)
            path.chmod(0o600)
        seq = self.rows("select sequence from results")[0][0]
        self.facts = dict(
            schema="kontor/checkpoint-review@1", outcome="failure_confirmed",
            reviewer="codex:/root/independent", assignment_id=receipt["assignment_id"],
            goal_id="old", sequence=seq, prompt_hash=sha(order), report_sha256=sha(report),
            executor=c["worker"], verifier=receipt["verifier"], repository="local:fixture",
            branch=self.git("symbolic-ref", "HEAD"), baseline=h.original_commit,
            revision=c["rejected"], current=current, evidence=intent["evidence"],
            **{key: p[key] for key in ("project_id", "workspace_id", "cwd", "epic", "task")})
        self.save()
        p["correction"].update(checkpoint_path=str(self.review), rejected_commit=c["rejected"],
                               prompt_hash=sha(order))
        self.place.write_text(json.dumps(p))

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.host.cwd), *args], text=True).strip()

    def rows(self, query):
        db = sqlite3.connect(guidance._state_file(self.host.project).as_uri() + "?mode=ro", uri=True)
        try:
            return db.execute(query).fetchall()
        finally:
            db.close()

    def save(self):
        self.review.write_text(json.dumps(self.facts))
        self.review.chmod(0o600)
        self.anchor = {k: self.facts[k] for k in (
            "assignment_id", "evidence", "baseline", "revision", "current", "reviewer")}
        self.anchor["review_sha256"] = sha(self.review.read_bytes())

    def preview(self):
        return delivery.preflight(self.host.root, fixture.BINDING_SWE, self.job, self.place)

    def grant(self, **terms):
        return authorize(self.host, self.job, self.place, deadline=self.host.original_deadline,
                         fresh_checkpoint=self.anchor, **terms)

    def test_descendant_requires_separate_authority_and_one_delivery(self):
        denied = self.preview()
        self.assertEqual(denied["reason"], "bounded_continuation_required", denied)
        self.assertEqual(denied["checkpoint"], self.anchor)
        self.grant()
        self.assertEqual(self.preview()["status"], "ready", self.preview())
        original = self.rows("select * from results")
        for _ in range(2):
            self.assertEqual(self.host.deliver(self.job, self.place)["status"], "accepted")
        self.assertEqual(original, self.rows("select * from results"))
        proof = self.host.state("fresh")["correction_proof"]
        self.assertEqual(proof["checkpoint"], self.anchor)
        self.assertEqual(proof["round"], 1)
        self.host.world.process_requests()
        messages = self.host.world.agents[self.case["worker"]]["messages"]
        self.assertEqual(sum(item["kind"] == "order" for item in messages), 1)

    def refused(self, reason):
        ledger = guidance._state_file(self.host.project)
        before = ledger.read_bytes()
        result = self.preview()
        self.assertEqual(result.get("reason"), reason, result)
        with self.assertRaisesRegex(ValueError, reason):
            self.host.deliver(self.job, self.place)
        self.assertEqual(sha(before), sha(ledger.read_bytes()))
        self.assertFalse(self.host.world.requests())

    def test_identity_and_checkout_even_if_issuer_pins_bad_claim(self):
        for key in self.facts:
            with self.subTest(key=key):
                old = self.facts[key]
                self.facts[key] = old + 1 if key == "sequence" else "wrong"
                self.save()
                self.grant()
                self.refused("checkpoint_unproven")
                self.facts[key] = old
        self.facts["reviewer"] = "codex:/root/" + self.case["worker"]
        self.save()
        self.grant()
        self.refused("checkpoint_unproven")

    def test_issuer_anchor_and_private_files(self):
        self.grant()
        self.facts["reviewer"] = "codex:/root/different"
        self.save()
        self.refused("checkpoint_mismatch")
        self.review.chmod(0o644)
        self.refused("checkpoint_unproven")
        self.review.chmod(0o600)
        for file in ("order.txt", "report.md", "review.json"):
            path = self.host.root / file
            data = path.read_bytes()
            path.write_bytes(data + b"changed")
            self.refused("checkpoint_unproven")
            path.write_bytes(data)
        self.review.unlink()
        self.refused("checkpoint_unproven")

    def test_unrelated_git_history_and_changed_head(self):
        self.grant()
        tree = self.git("rev-parse", "HEAD^{tree}")
        foreign = self.git("commit-tree", tree, "-m", "foreign")
        self.git("update-ref", "HEAD", foreign)
        self.refused("checkout_changed")
        self.facts["current"] = foreign
        self.save()
        doc = json.loads(self.place.read_text())
        doc["commit"] = foreign
        self.place.write_text(json.dumps(doc))
        self.grant()
        self.refused("checkpoint_unproven")

    def test_revoke_exhaust_and_preserve_prior_costs(self):
        grant = self.grant()
        self.assertEqual(self.preview()["remaining"], {"financial": 70, "compute": 900})
        grant.write_text(json.dumps(dict(json.loads(grant.read_text()), status="revoked")))
        self.refused("revoked")
        for resource in ("financial", "compute"):
            limits = {"financial": [100, 20, 10], "compute": [1000, 0, 100]}
            limits[resource] = [100, 99, 2]
            self.grant(limits=limits)
            self.refused(resource + "_exhausted")
        self.host.original_deadline = None
        self.grant()
        self.refused("authority_mismatch")

    def test_original_scope_must_match_despite_policy_upgrade(self):
        self.grant()
        doc = json.loads(self.place.read_text())
        doc["correction"]["policy_hash"] = "d" * 64
        self.place.write_text(json.dumps(doc))
        self.refused("authority_mismatch")

    def test_archived_uses_delegated_fallback_once(self):
        self.host.world.archive_worker(self.case["worker"])
        doc = json.loads(self.place.read_text())
        doc["correction"].pop("message_id")
        self.place.write_text(json.dumps(doc))
        self.grant()
        for _ in range(2):
            self.assertEqual(self.host.deliver(self.job, self.place)["status"], "accepted")
        proof = self.host.state("fresh")["correction_proof"]
        self.assertEqual(proof["original_agent_id"], self.case["worker"])
        self.assertEqual(proof["checkpoint"], self.anchor)
        self.assertEqual(len(self.host.world.agents), 2)
        self.assertEqual(len(self.rows("select * from delivery_spend")), 1)

    def test_busy_does_not_authorize_replacement(self):
        self.grant()
        world = self.host.world
        world.agents[self.case["worker"]].update(status="running", activeTurn=dict(turnId="busy"))
        world.write()
        with self.assertRaisesRegex(ValueError, "settled|busy"):
            self.host.deliver(self.job, self.place)
        self.assertFalse(world.requests())
        self.assertEqual(len(world.agents), 1)

    def test_unissued_expired_and_oversized_bounds(self):
        self.refused("bounded_continuation_required")
        self.grant()
        p = json.loads(self.place.read_text())
        self.place.write_text(json.dumps(dict(p, expires_at="2000-01-01T00:00:00Z")))
        self.refused("hard_deadline")
        p["correction"]["remaining_budget"] = 100000
        self.place.write_text(json.dumps(p))
        self.refused("invalid_placement")

    def test_supplement_does_not_replace_known_deadline_or_baseline(self):
        from kontor_fleet.reconciliation import native_limits

        p = json.loads(self.place.read_text())
        intent = p["correction"]
        data = dict(intent, fresh_checkpoint=self.anchor, history=intent["rejection_history"])
        for line in ("Expires: 2000-01-01T00:00:00Z", " expires: unknown", "Baseline: " + "f" * 40):
            with self.subTest(line=line), self.assertRaises(ValueError):
                native_limits(p, data, [line])

    def test_revalidate_after_subscription_before_release(self):
        self.grant()

        def invalidate(*_):
            (self.host.root / "report.md").write_text("Superseded during subscription.")
            return True

        with patch.object(dispatch.follow, "subscribe", side_effect=invalidate):
            with self.assertRaisesRegex(ValueError, "checkpoint_unproven"):
                self.host.deliver(self.job, self.place)
        self.host.world.process_requests()
        messages = self.host.world.agents[self.case["worker"]]["messages"]
        self.assertFalse(any(item["kind"] == "order" for item in messages))

    def with_context(self):
        import uuid

        world = self.host.world
        agent = world.agents[self.case["worker"]]
        title = self.case["title"]
        ready, hint = [world.peer(fixture.LEAD, title + "\n" + body, str(uuid.uuid4())) for body in (
            "Placement only. Wait for the exact order.", "Scope clarification on the same order.")]
        old, agent["entries"] = agent["entries"], []
        world.add_entry(agent, ready, "probe")
        world.add_entry(agent, dict(type="assistant_message", text="READY"), "probe")
        for entry in old:
            world.add_entry(agent, entry["item"], entry["turnId"])
        world.add_entry(agent, hint, "clarification")
        world.add_entry(agent, dict(type="assistant_message", text="Understood."), "clarification")
        world.write()
        peers = [ready, old[0]["item"], hint]
        path = self.host.root / "messages.json"
        path.write_text(json.dumps(peers))
        path.chmod(0o600)
        self.facts["context"] = [dict(kind=kind, message_id=row["callId"].split(":")[1],
                                      sha256=sha(row["agentMessage"]["text"].encode()))
                                 for row, kind in zip(peers, ("readiness", "order", "clarification"), strict=True)]
        self.save()
        self.anchor["context"] = self.facts["context"]
        self.grant()
        return agent

    def test_reviewed_original_peer_context(self):
        self.with_context()
        self.assertEqual(self.preview()["status"], "ready", self.preview())
        self.assertEqual(self.host.deliver(self.job, self.place)["status"], "accepted")
        self.assertEqual(self.host.state("fresh")["correction_proof"]["checkpoint"], self.anchor)

    def test_reviewed_context_does_not_cover_changed_input(self):
        agent = self.with_context()
        agent["entries"][-2]["item"]["agentMessage"]["text"] += " New assignment."
        self.host.world.write()
        with self.assertRaisesRegex(ValueError, "context"):
            self.host.deliver(self.job, self.place)
        self.assertFalse(self.host.world.requests())

    def test_readiness_and_approval_are_not_inferred_from_the_title(self):
        from kontor_fleet.reconciliation import reviewed_inputs

        agent = self.with_context()
        rows = [e["item"] for e in agent["entries"]]
        for index, change in ((1, {"text": "Working"}), (2, {"callId": rows[0]["callId"]})):
            with self.subTest(index=index), self.assertRaises(ValueError):
                reviewed_inputs(rows[:index] + [dict(rows[index], **change)] + rows[index+1:],
                                fixture.LEAD, self.anchor)
        with self.assertRaises(ValueError):
            reviewed_inputs(rows, self.case["worker"], self.anchor)
        with self.assertRaises(ValueError):
            reviewed_inputs(rows[:-2], fixture.LEAD, self.anchor)
        self.anchor["context"][2]["kind"] = "order"
        self.grant()
        self.refused("checkpoint_mismatch")

    def test_unreviewed_later_parent_text_cannot_shorten_or_change_the_order(self):
        import uuid

        agent = self.with_context()
        world = self.host.world
        world.add_entry(agent, world.peer(fixture.LEAD, "Stop.\nExpires: 2000-01-01T00:00:00Z",
                                          str(uuid.uuid4())), "late")
        world.write()
        with self.assertRaisesRegex(ValueError, "supersedes|Unknown parent"):
            self.host.deliver(self.job, self.place)
        self.assertFalse(world.requests())

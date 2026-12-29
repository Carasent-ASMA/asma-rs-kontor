"""Immutable order limits and paired pack preflight on a disposable repository."""

from __future__ import annotations

import hashlib
import json
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import dispatch, guidance, reconciliation as r


def git(root, *args):
    return subprocess.check_output(["git", "-C", root, *args], text=True).strip()


def utc(offset=600):
    return (datetime.now(timezone.utc) + timedelta(seconds=offset)).strftime("%Y-%m-%dT%H:%M:%SZ")


class Repository(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        git(self.root, "init", "-q")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "fixture@example.test")

    def commit(self, name):
        git(self.root, "add", "--all")
        git(self.root, "commit", "-q", "-m", name)
        return git(self.root, "rev-parse", "HEAD")


class Historical(Repository):
    def setUp(self):
        super().setUp()
        file = self.root / "sample"
        file.write_text("baseline")
        base = self.commit("baseline")
        file.write_text("work")
        revision = self.commit("work")
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE pins(assignment_id, scope, goal_id, prompt_hash);
            CREATE TABLE results(assignment_id, outcome, evidence_hash);
            CREATE TABLE dispatch(goal, body);
        """)
        self.order = "DEV • EX-1 • Implement"
        identity = guidance._hash(["a" * 64, "first"])
        receipt = self.root / "receipt.json"
        receipt.write_text(json.dumps(dict(assignment_id=identity, outcome="failed",
                                           executor="17ebdf4a-3f03-4a95-a43a-4adb95b43834", verifier="3cb65737-8150-42c5-8c33-15aa25ce4f36",
                                           evidence=dict(revision=revision))))
        evidence = hashlib.sha256(receipt.read_bytes()).hexdigest()
        prompt = hashlib.sha256(self.order.encode()).hexdigest()
        self.db.execute("INSERT INTO pins VALUES(?,?,?,?)", (identity, "a"*64, "first", prompt))
        self.db.execute("INSERT INTO results VALUES(?,?,?)", (identity, "failed", evidence))
        self.entry = dict(assignment_id=identity, evidence=evidence,
                          goal_id="first", rejected_commit=revision)
        self.sent = dict(assignment_id=identity, prompt_hash=prompt,
                         placement_commit=base, placement_expiry=utc())
        self.grant = dict(assignment_id=identity, evidence=evidence, baseline=base, revision=revision)
        self.intent = dict(failed_assignment_id=identity, failed_goal_id="first", evidence=evidence,
                           agent_id="17ebdf4a-3f03-4a95-a43a-4adb95b43834", evidence_path=str(receipt),
                           original_commit=base, rejected_commit=revision, round=1,
                           original_expires_at=self.sent["placement_expiry"],
                           rejection_history=[self.entry])
        self.sent["agent_id"] = self.intent["agent_id"]
        self.place = dict(cwd=str(self.root), task="EX-1", commit=revision,
                          project_id="p", workspace_id="w", expires_at=utc(300))

    def assess(self, **kwargs):
        self.db.execute("PRAGMA query_only=ON")
        return r.inspect(self.db, dict(self.place, correction=json.dumps(self.intent)), **kwargs)

    def blocker(self, **kwargs):
        gap = self.assess(**kwargs)
        self.assertIsNotNone(gap)
        return gap

    def test_one_decision_for_missing_limits_across_proposals(self):
        before = self.db.total_changes
        first = self.assess()
        self.assertFalse(first["replay"])
        self.assertEqual(first["reason"], "native_order_required")
        self.assertTrue(all(first[k] for k in ("owner", "condition", "action")))
        self.place["expires_at"] = utc(-100)
        self.intent["original_expires_at"] = utc(20000)
        self.assertEqual(first["decision_id"], self.blocker()["decision_id"])
        self.assertEqual(before, self.db.total_changes)
        self.assertIsNone(r.inspect(self.db, self.place))

    def test_existing_rejection_must_remain_proven(self):
        self.assertIsNone(self.assess(fresh_checkpoint=self.grant))
        self.intent["evidence"] = "0" * 64
        self.assertEqual(self.blocker(fresh_checkpoint=self.grant)["reason"], "rejection_mismatch")
        self.intent["evidence"] = self.grant["evidence"]
        Path(self.intent["evidence_path"]).write_text("{}")
        gap = self.blocker(fresh_checkpoint=self.grant)
        self.assertEqual(gap["reason"], "rejection_receipt_required")
        self.assertEqual(gap["status"], "held")

    def test_unbound_revision_cannot_be_inferred_from_correction(self):
        path = Path(self.intent["evidence_path"])
        receipt = json.loads(path.read_text())
        del receipt["evidence"]["revision"]
        path.write_text(json.dumps(receipt))
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        self.db.execute("UPDATE results SET evidence_hash=?", (digest,))
        self.intent["evidence"] = self.entry["evidence"] = self.grant["evidence"] = digest
        gap = self.blocker(fresh_checkpoint=self.grant)
        self.assertEqual(gap["reason"], "rejection_revision_unproven")
        self.assertEqual(gap["status"], "terminal")
        self.assertFalse(gap["replay"])

    def test_incomplete_or_lapsed_fresh_checkpoint(self):
        self.intent["rejection_history"].append(self.entry)
        self.assertEqual(self.blocker(fresh_checkpoint=self.grant)["reason"], "checkpoint_mismatch")
        self.intent["rejection_history"].pop()
        self.intent["original_expires_at"] = utc(-5)
        self.assertEqual(self.blocker(fresh_checkpoint=self.grant)["reason"], "checkpoint_mismatch")

    def test_adverse_reassessment_requires_new_verdict(self):
        self.db.execute("CREATE TABLE reassessments(assignment_id,original_evidence_hash,evidence_hash)")
        self.db.execute("UPDATE results SET outcome='verified',evidence_hash=?", ("a"*64,))
        self.db.execute("INSERT INTO reassessments VALUES(?,?,?)", (
            self.grant["assignment_id"], "a"*64, self.grant["evidence"]))
        self.assertIsNone(self.assess(fresh_checkpoint=self.grant))
        self.intent["evidence"] = "a"*64
        self.assertEqual(self.blocker(fresh_checkpoint=self.grant)["reason"], "rejection_mismatch")

    def test_expired_original_limit_stays_terminal(self):
        self.intent["original_expires_at"] = self.sent["placement_expiry"] = utc(-5)
        state = dict(phase="accepted", attempts=[self.sent], slot=guidance._hash(["p", "w"]))
        self.db.execute("INSERT INTO dispatch VALUES(?,?)", ("first", json.dumps(state)))
        self.assertEqual(self.blocker(fresh_checkpoint=self.grant)["status"], "terminal")

    def test_ledger_limits_cannot_be_reauthored(self):
        state = dict(phase="accepted", attempts=[self.sent], slot=guidance._hash(["p", "w"]))
        self.db.execute("INSERT INTO dispatch VALUES(?,?)", ("first", json.dumps(state)))
        self.assertIsNone(self.assess())
        self.place["delivery_id"] = "9"*64
        self.assertEqual(self.blocker()["reason"], "mandate_mismatch")
        del self.place["delivery_id"]
        self.intent["original_expires_at"] = utc(3200)
        self.assertEqual(self.blocker(fresh_checkpoint=self.grant)["reason"], "original_limits_changed")

    def test_fresh_placement_cannot_disguise_replay(self):
        validated = dict(self.intent, history=[self.entry])
        with self.assertRaisesRegex(ValueError, "original assignment limits"):
            r.native_limits(self.place, validated, [self.order])
        fresh = dict(validated, fresh_checkpoint=self.grant)
        r.native_limits(self.place, fresh, [self.order])
        for field in self.grant:
            altered = dict(self.grant, **{field: "f" * 64})
            with self.subTest(field=field), self.assertRaises(ValueError):
                r.native_limits(self.place, dict(fresh, fresh_checkpoint=altered), [self.order])
        with self.assertRaises(ValueError):
            r.native_limits(self.place, dict(fresh, history=[self.entry] * 2), [self.order] * 2)
        for line in ["Expires: " + utc(-1), "Expires: " + utc(5), "Expires:",
                     " Expires: " + utc(1), "Baseline: " + "0" * 40, "Baseline:"]:
            with self.subTest(line=line), self.assertRaises(ValueError):
                r.native_limits(self.place, fresh, [self.order + "\n" + line])
        other = git(self.root, "commit-tree", "HEAD^{tree}", "-m", "unrelated")
        with self.assertRaisesRegex(ValueError, "baseline continuity"):
            r.native_limits(self.place, dict(fresh, original_commit=other,
                            fresh_checkpoint=dict(self.grant, baseline=other)), [self.order])


class Upgrade(Repository):
    def setUp(self):
        super().setUp()
        self.pin = self.root / "config-example/orchestration/workflow-pack.yml"
        self.pin.parent.mkdir(parents=True)
        self.pin.write_text("repository: fixture/pack\nrevision: " + "a"*40 + "\n")
        self.commit("old")
        self.old = self.root.parent / (self.root.name + "-old")
        git(self.root, "worktree", "add", "-q", "--detach", self.old, "HEAD")
        self.addCleanup(shutil.rmtree, self.old)
        self.new = "b"*40
        self.pin.write_text("repository: fixture/pack\nrevision: " + self.new + "\n")
        self.mirrors = []
        package = Path(r.__file__).parent
        for mirror in (".agents", ".github"):
            skills = self.root / mirror / "skills"
            resource = skills / ".pack/workflow/readme.md"
            resource.parent.mkdir(parents=True)
            resource.write_text("reference")
            dest = skills / "epic-orchestration/scripts/kontor_fleet"
            dest.mkdir(parents=True)
            for source in package.glob("*.py"):
                shutil.copyfile(source, dest / source.name)
            self.mirrors.append(dest)
        self.head = self.commit("release")

    def test_no_checkout_or_ledger_write(self):
        def snapshot():
            return [(str(p), p.stat().st_mtime_ns, hashlib.sha256(p.read_bytes()).hexdigest())
                    for base in [self.root, self.old] for p in sorted(base.rglob("*")) if p.is_file()]
        (self.old / "concurrent").write_text("preserve")
        before = snapshot()
        with patch.object(guidance, "_history", side_effect=AssertionError):
            pair = r.workflow(self.old, self.root, self.new)
        self.assertEqual(before, snapshot())
        self.assertEqual(pair["status"], "ready", pair)
        self.assertEqual(pair["installed_commit"], self.head)
        self.assertTrue(pair["diverged"])
        self.assertEqual(r.workflow(self.old, self.root, "a"*40)["status"], "held")

    def test_hidden_or_ignored_overrides(self):
        git(self.root, "update-index", "--assume-unchanged", str(self.pin))
        self.assertEqual(r.workflow(self.old, self.root, self.new)["status"], "held")
        git(self.root, "update-index", "--no-assume-unchanged", str(self.pin))
        (self.root / ".gitignore").write_text("AGENTS.md\n")
        (self.root / "AGENTS.md").write_text("unexpected")
        self.assertEqual(r.workflow(self.old, self.root, self.new)["status"], "held")

    def test_modified_staged_extra_or_misrendered_package(self):
        for dest in self.mirrors:
            path = dest / "dispatch.py"
            raw = path.read_bytes()
            path.write_bytes(raw + b"\n")
            self.assertEqual(r.workflow(self.old, self.root, self.new)["status"], "held")
            git(self.root, "add", "--", str(path))
            path.write_bytes(raw)
            self.assertEqual(r.workflow(self.old, self.root, self.new)["status"], "held")
            git(self.root, "add", "--", str(path))
            (dest / "extra.py").write_text("bad")
            self.assertEqual(r.workflow(self.old, self.root, self.new)["status"], "held")
            (dest / "extra.py").unlink()
        for dest in self.mirrors:
            (dest / "dispatch.py").write_bytes(b"drift")
        self.commit("mirrors identical but incompatible with installed package")
        self.assertEqual(r.workflow(self.old, self.root, self.new)["status"], "held")


class NativeHistorical(unittest.TestCase):
    def test_new_mandate_allows_one_new_order_without_replaying_legacy_work(self):
        from test_fleet_delivery import authorize, fixture
        from kontor_fleet import delivery

        host = fixture.SupervisedCorrectionTests()
        host.setUp()
        self.addCleanup(host.doCleanups)
        self.enterContext(patch.object(dispatch.follow, "subscribe", return_value=True))
        self.enterContext(patch.object(dispatch.reply, "wait", return_value=None))
        write = host.write_assignment

        def old_format(goal, role, operation, risk, brief):
            if goal == "old":
                brief = brief.split("\nBaseline:")[0]
            return write(goal, role, operation, risk, brief)

        with patch.object(host, "write_assignment", side_effect=old_format):
            case = host.make_native_case(hints=(), original_goal="old", correction_goal="fresh")
        assignment, placement = case["assignment"], case["placement"]
        preview = delivery.preflight(host.root, fixture.BINDING_SWE, assignment, placement)
        self.assertEqual(preview["reason"], "native_order_required")
        with self.assertRaisesRegex(ValueError, "original assignment limits"):
            host.deliver(assignment, placement)
        checkpoint = r._checkpoint(case["intent"])
        grant = authorize(host, assignment, placement, deadline=host.original_deadline,
                          fresh_checkpoint=checkpoint)
        preview = delivery.preflight(host.root, fixture.BINDING_SWE, assignment, placement)
        self.assertEqual(preview["status"], "ready", preview)
        self.assertFalse(preview["execution_authorized"])
        for _ in range(2):
            self.assertEqual(host.deliver(assignment, placement)["status"], "accepted")
        state = host.state("fresh")
        self.assertEqual(state["delivery"]["id"], grant.stem)
        self.assertEqual(state["correction_proof"]["round"], 1)
        self.assertEqual(state["correction_proof"]["failed_assignment_id"], checkpoint["assignment_id"])
        host.world.process_requests()
        messages = host.world.agents[case["worker"]]["messages"]
        self.assertEqual(sum(item["kind"] == "order" for item in messages), 1)

"""Verify guidance replay and independent receipts without a provider or daemon."""

from __future__ import annotations

import hashlib
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
from kontor_fleet import guidance  # noqa: E402

ROUTE = dict(
    provider="local",
    model="example/v1",
    effort="high",
    binding_key="team/example/build",
    policy_hash="a" * 64,
)
PROJECT = "schema_version: 1\nproject: {key: TEST, resource_roots: {a: org/a, b: org/b}}\n"


def write(path: Path, fields: dict) -> Path:
    path.write_text(json.dumps(fields), encoding="utf-8")
    return path


class GuidanceTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.entry = self.root / "orchestration/orchestration.yml"
        self.entry.parent.mkdir()
        self.entry.write_text(PROJECT)
        self.tooling = self.entry.with_name("tooling.yml")
        self.tooling.write_text("direct_delivery:\n  roles: {team/example/build: DEV}\n")
        self.state = self.root / "state"
        env = patch.dict(os.environ, XDG_STATE_HOME=str(self.state))
        env.start()
        self.addCleanup(env.stop)
        self.requests = []
        self.override = {}
        cli = patch.object(subprocess, "run", side_effect=self.cli)
        cli.start()
        self.addCleanup(cli.stop)

    def cli(self, args, *, input, **kwargs):
        self.assertEqual(args, ["kontor", "guidance", "--request", "stdin"])
        request = json.loads(input)
        self.requests.append(request)
        history = request["history"]
        level = "guided" if not history else "structured"
        if request["goal_id"].startswith("eligible-"):
            level = "guided" if request["trial_pending"] else "minimal"
        prompt = request["brief"] + "\n\nGenerated-only text " + level
        body = dict(
            profile="c" * 64,
            level=level,
            goal_id=request["goal_id"],
            reason="example",
            prompt=prompt,
            sample_count=len(history),
            prompt_hash=hashlib.sha256(prompt.encode()).hexdigest(),
            proposal_only=True,
            native_actuation_authorized=False,
        )
        body.update(self.override)
        return subprocess.CompletedProcess(
            args, 0, stdout=json.dumps({"status": 200, "body": body})
        )

    def prepare(self, goal, route=ROUTE, **changes):
        fields = dict(
            goal_id=goal,
            role="builder",
            operation="build",
            risk="routine",
            brief="Private brief — check the result",
        )
        fields.update(changes)
        return guidance.prepare(self.root, route, write(self.root / f"{goal}.json", fields))

    def receipt(self, pin, outcome="verified", payload=None, prefix="", **changes):
        fields = dict(
            assignment_id=pin["assignment_id"],
            executor="worker",
            verifier="reviewer",
            outcome=outcome,
        )
        fields.update(changes)
        evidence = (
            payload if payload is not None else {"test_marker": "private-proof-" + pin["goal_id"]}
        )
        proof = write(self.root / f"{prefix}proof.json", {**fields, "evidence": evidence})
        return write(self.root / f"{prefix}result.json", {**fields, "evidence_path": str(proof)})

    def record(self, pin, *args, **kwargs):
        return guidance.record(self.root, self.receipt(pin, *args, **kwargs))

    def adverse(self, pin, first, *, prefix="adverse-", source="", payload=None, **changes):
        fields = dict(
            assignment_id=pin["assignment_id"],
            executor="worker",
            verifier="second-review",
            outcome="failed",
            original_evidence_hash=first["evidence_hash"],
        )
        fields.update(changes)
        proof = write(
            self.root / f"{prefix}proof.json",
            {**fields, "evidence": payload if payload is not None else {"check": pin["goal_id"]}},
        )
        return write(
            self.root / f"{prefix}result.json",
            {
                **fields,
                "evidence_path": str(proof),
                "original_evidence_path": str(self.root / f"{source}proof.json"),
            },
        )

    def test_lead_result_receipt_hints_how_to_send_a_correction(self):
        lead = self.prepare("lead")
        plain = self.prepare("plain")
        with guidance._history(guidance._config(self.root)[0]) as db:
            db.execute(
                "CREATE TABLE dispatch (goal TEXT PRIMARY KEY, revision INTEGER NOT NULL, "
                "body TEXT NOT NULL)"
            )
            db.execute(
                "INSERT INTO dispatch VALUES (?,?,?)",
                ("lead", 1, json.dumps(dict(revision=1, attempts=[{}], parent_delivery=True))),
            )
        result = self.record(lead)
        self.assertTrue(result["recorded"])
        self.assertEqual(result["note"], guidance._LEAD_CORRECTION_NOTE)
        self.assertIn("fleet dispatch", result["note"])
        amended = guidance.record(self.root, self.adverse(lead, result))
        self.assertEqual(amended["note"], guidance._LEAD_CORRECTION_NOTE)
        self.assertNotIn("note", self.record(plain))

    def test_lead_note_returns_empty_on_damaged_dispatch_table(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY)")
        self.assertEqual(guidance._lead_note(db, "lead"), {})

    def test_adverse_reassessment_preserves_settlement_and_both_pin_cutoffs(self):
        one = self.prepare("one")
        original = self.receipt(one)
        first = guidance.record(self.root, original)
        old = self.prepare("old")
        prior = self.requests[-1]["history"]
        correction = self.adverse(one, first)
        amended = guidance.record(self.root, correction)
        self.assertTrue(amended["recorded"])
        self.assertFalse(guidance.record(self.root, correction)["recorded"])
        self.assertEqual(amended["original_evidence_hash"], first["evidence_hash"])
        self.assertEqual(guidance.record(self.root, original), dict(first, recorded=False))
        self.assertEqual(self.prepare("old"), old)
        self.assertEqual(self.requests[-1]["history"], prior)
        new = self.prepare("new")
        adjusted = [dict(prior[0], outcome="failed", evidence_hash=amended["evidence_hash"])]
        self.assertEqual(self.requests[-1]["history"], adjusted)
        self.prepare("unrelated", role="reviewer")
        self.assertEqual(self.requests[-1]["history"], [])
        other = self.prepare("one", {**ROUTE, "model": "fallback"})
        with self.assertRaisesRegex(guidance.GuidanceError, "goal already"):
            self.record(other, prefix="other-")
        next_record = self.record(old)
        self.assertTrue(guidance.record(self.root, self.adverse(old, next_record))["recorded"])
        self.assertEqual(self.prepare("new"), new)
        self.assertEqual(self.requests[-1]["history"], adjusted)
        self.prepare("last")
        self.assertEqual([x["outcome"] for x in self.requests[-1]["history"]], ["failed"] * 2)
        with guidance._history(guidance._config(self.root)[0]) as db:
            self.assertEqual(
                db.execute("SELECT outcome FROM results").fetchall(), [("verified",)] * 2
            )

    def test_reassessment_requires_exact_original_executor_and_new_independent_proof(self):
        pin = self.prepare("identity")
        first = self.record(pin)
        other = self.prepare("other")
        for delta in (
            {"verifier": " WORKER "},
            {"executor": "other"},
            {"assignment_id": other["assignment_id"]},
            {"original_evidence_hash": "d" * 64},
            {"outcome": "verified"},
            {"outcome": "intervention"},
            {"payload": {}},
            {"payload": {"test_marker": "private-proof-identity"}},
        ):
            with self.subTest(delta=delta), self.assertRaises(guidance.GuidanceError):
                guidance.record(self.root, self.adverse(pin, first, **delta))
        correction = self.adverse(pin, first)
        entry = json.loads(correction.read_text())
        for key in ("original_evidence_hash", "original_evidence_path"):
            with self.assertRaises(guidance.GuidanceError):
                guidance.record(
                    self.root, write(correction, {k: v for k, v in entry.items() if k != key})
                )
        write(correction, entry)
        proof = Path(entry["evidence_path"])
        tampered = json.loads(proof.read_text())
        del tampered["original_evidence_hash"]
        write(proof, tampered)
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, correction)
        self.adverse(pin, first)
        original = Path(entry["original_evidence_path"])
        original.write_text(original.read_text() + " ")
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, correction)
        self.prepare("unchanged")
        self.assertEqual(self.requests[-1]["history"][0]["outcome"], "verified")

    def test_no_positive_reassessment_or_upgrade_from_unsettled_or_adverse_results(self):
        pin = self.prepare("open")
        request = self.receipt(pin)
        sha = hashlib.sha256((self.root / "proof.json").read_bytes()).hexdigest()
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, self.adverse(pin, dict(evidence_hash=sha)))
        self.assertTrue(guidance.record(self.root, request)["recorded"])
        for status in ("inconclusive", "intervention", "failed"):
            pin = self.prepare(status)
            observation = self.record(pin, status)
            for target in ("failed", "verified"):
                with self.assertRaises(guidance.GuidanceError):
                    guidance.record(self.root, self.adverse(pin, observation, outcome=target))

    def test_concurrent_reassessments_commit_one_effect_and_block_proof_reuse(self):
        pin = self.prepare("source")
        first = self.record(pin)
        request = self.adverse(pin, first)
        with ThreadPoolExecutor(max_workers=4) as pool:
            replies = list(pool.map(lambda _: guidance.record(self.root, request), range(4)))
        self.assertEqual(sum(r["recorded"] for r in replies), 1)
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, self.adverse(pin, first, payload={"different": True}))
        other = self.prepare("other")
        self.assertEqual(len(self.requests[-1]["history"]), 1)
        with self.assertRaises(guidance.GuidanceError):
            self.record(other, payload={"check": "source"})
        second = self.record(other)
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, self.adverse(other, second, payload={"check": "source"}))
        self.assertTrue(guidance.record(self.root, self.adverse(other, second))["recorded"])

    def test_reassessment_replay_uses_history_at_pin_even_with_no_result_between(self):
        first, second = self.prepare("first"), self.prepare("second")
        first_record = self.record(first)
        one = self.adverse(first, first_record)
        second_record = self.record(second, prefix="next-")
        two = self.adverse(second, second_record, prefix="other-", source="next-")
        guidance.record(self.root, one)
        mid = self.prepare("middle")
        middle = self.requests[-1]["history"]
        self.assertEqual([r["outcome"] for r in middle], ["failed", "verified"])
        guidance.record(self.root, two)
        self.prepare("end")
        self.assertEqual([r["outcome"] for r in self.requests[-1]["history"]], ["failed", "failed"])
        self.assertEqual(self.prepare("middle"), mid)
        self.assertEqual(self.requests[-1]["history"], middle)

    def test_reassessment_cutoff_and_pin_commit_together(self):
        pin = self.prepare("original")
        first = self.record(pin)
        guidance.record(self.root, self.adverse(pin, first))
        project = guidance._config(self.root)[0]
        with guidance._history(project) as db:
            db.execute("""CREATE TRIGGER interrupt BEFORE INSERT ON pin_reassessments
                BEGIN SELECT RAISE(ABORT, 'interrupted'); END""")
        with self.assertRaises(guidance.GuidanceError):
            self.prepare("new")
        with guidance._history(project) as db:
            self.assertEqual(db.execute("SELECT goal_id FROM pins").fetchall(), [("original",)])
            db.execute("DROP TRIGGER interrupt")
        self.prepare("new", brief="unpinned on interruption")
        self.assertEqual(self.requests[-1]["history"][0]["outcome"], "failed")

    def test_stale_reassessment_cannot_influence_a_new_pin(self):
        pin = self.prepare("stale")
        first = self.record(pin)
        correction = self.adverse(pin, first)
        guidance.record(self.root, correction)
        with guidance._history(guidance._config(self.root)[0]) as db:
            # Corrupt only the synthetic test ledger.
            db.execute("UPDATE results SET evidence_hash=?", ("b" * 64,))
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, correction)
        with self.assertRaises(guidance.GuidanceError):
            self.prepare("new")
        self.assertEqual(len(self.requests), 1)
        self.prepare("unrelated", operation="other")
        self.assertEqual(self.requests[-1]["history"], [])

    def original_scope(self):
        return dict(ROUTE, project=guidance._config(self.root)[0], settings={}, role="DEV",
                    operation="build", risk="routine")

    def test_recover_original_work_without_reissuing_or_recomputing_route(self):
        brief = "DEV • SYN-3 • Original assignment"
        pin = self.prepare("recover", role="DEV", brief=brief)
        self.record(pin, outcome="failed")
        project = guidance._config(self.root)[0]
        with guidance._history(project) as db:
            db.execute("DROP TABLE pin_work")
            before = list(db.execute("SELECT * FROM results"))
        values = dict(kind="recover-work-v1", scope=self.original_scope(), assignment_id=pin["assignment_id"], goal_id="recover",
                      prompt=pin["prompt"], brief=brief)
        proof = self.root / "scope.json"
        for change in (dict(extra="unexpected"), dict(goal_id="other"), dict(assignment_id="c"*64),
                       dict(scope=dict(self.original_scope(), role="QA")),
                       dict(prompt="changed"), dict(brief=brief.replace("3", "4"))):
            write(proof, dict(values, **change))
            proof.chmod(0o600)
            with self.assertRaises(ValueError):
                guidance.record(self.root, proof)
        write(proof, values)
        proof.chmod(0o644)
        with self.assertRaises(ValueError):
            guidance.record(self.root, proof)
        proof.chmod(0o600)
        self.tooling.write_text("guidance: {minimum: structured}\ndirect_delivery:\n  roles: {team/example/build: DEV}\n")
        for expected in (True, False):
            self.assertEqual(guidance.record(self.root, proof)["recovered"], expected)
        with guidance._history(project) as db:
            self.assertEqual(list(db.execute("SELECT * FROM results")), before)
            self.assertEqual(db.execute("SELECT COUNT(*) FROM pins").fetchone()[0], 1)
        self.assertEqual(len(self.requests), 1)

    def test_reader_scope_is_independent_of_display_title(self):
        from kontor_fleet import dispatch
        for i, (role, brief) in enumerate((
            ("QA", "QA • Check this"), ("AUD", "JUDGE • SYN-3 • Audit"),
            ("SA", "Read and assess"), ("UAT", "UAT • Signoff"),
            ("TPM", "Check"), ("BA", "Assess"), ("UX", "Read"),
            ("TW", "Read"), ("LSA", "Review"),
        )):
            with self.subTest(role=role):
                self.tooling.write_text("direct_delivery:\n  roles: {team/example/build: " + role + "}\n")
                goal = "reader-" + str(i)
                pin = self.prepare(goal, role=role, brief=brief)
                self.record(pin, outcome="failed", prefix=goal)
                project = guidance._config(self.root)[0]
                with guidance._history(project) as db:
                    self.assertFalse(dispatch._unresolved_work(db, "DEV", "SYN-3", None, set()))
                    db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
                scope = dict(self.original_scope(), role=role)
                proof = write(self.root / "recover.json", dict(
                    kind="recover-work-v1", scope=scope, assignment_id=pin["assignment_id"],
                    goal_id=goal, brief=brief, prompt=pin["prompt"]))
                proof.chmod(0o600)
                self.assertTrue(guidance.record(self.root, proof)["recovered"])
                self.assertFalse(guidance.record(self.root, proof)["recovered"])
        self.tooling.write_text("direct_delivery:\n  roles: {team/example/build: QA}\n")
        with self.assertRaisesRegex(ValueError, "contradicts"):
            self.prepare("contradiction", role="QA", brief="SWE • SYN-3 • Change code")

    def test_legacy_chore_needs_independent_ticket_specific_evidence(self):
        from kontor_fleet import dispatch
        self.enterContext(patch.object(guidance, "_original_vendor", return_value="red"))
        pin = self._legacy_writer("legacy", "Fix the notes")
        identity = pin["assignment_id"]
        project = guidance._config(self.root)[0]
        self.record(pin, outcome="failed", prefix="old", payload={"failed": True})
        original = write(self.root / "legacy.assignment.json", dict(
            goal_id="legacy", role="DEV", operation="build", risk="routine", brief="Fix the notes"))
        with patch.object(guidance, "prepare", side_effect=AssertionError("untyped writer")):
            self.assertFalse(guidance.retained_work(self.root, original, lambda _: [ROUTE]))
        self.enterContext(patch.dict(os.environ, PASEO_AGENT_ID="owner"))
        old = dict(kind="propose-separation-v1", assignment_id=identity, goal_id="legacy",
                   scope=self.original_scope(), brief="Fix the notes", prompt=pin["prompt"],
                   separate_from="SYN-9", owner="owner", basis_sha256="e"*64)
        path = write(self.root / "proposal.json", old)
        path.chmod(0o600)
        for title in ("DEV • SYN-9 • Same work", "SWE • SYN-9 • Conflict", "DEV • SYN-9: Earlier"):
            other = self._legacy_writer("keyed-"+str(len(title)), title)
            proposal = dict(old, goal_id="keyed-"+str(len(title)), brief=title, **other)
            with self.subTest(title=title), self.assertRaises(ValueError):
                guidance.record(self.root, write(path, proposal))
        with guidance._history(project) as db:
            db.execute("INSERT INTO pin_work VALUES (?,?,?)", (identity, hashlib.sha256(pin["prompt"].encode()).hexdigest(), "x"))
        with self.assertRaisesRegex(ValueError, "unclassified"):
            guidance.record(self.root, write(path, old))
        with guidance._history(project) as db:
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (identity,))
        marker = guidance.record(self.root, write(path, old))["review_response"]
        def unresolved(ticket):
            with guidance._history(project) as db:
                return identity in dispatch._unresolved_work(db, "DEV", ticket, None, set())
        self.assertTrue(unresolved("SYN-9"))
        self.tooling.write_text("direct_delivery:\n  roles: {team/example/build: AUD}\n")
        review = self.prepare("audit", role="AUD", brief="AUD • SYN-9 • Review " + marker)
        self.tooling.write_text("direct_delivery:\n  roles: {team/example/build: DEV}\n")
        rid = review["assignment_id"]
        request = dict(old, kind="separate-work-v1", review_assignment_id=rid)
        def apply(**changes):
            return guidance.record(self.root, write(path, dict(request, **changes)))
        with self.assertRaises(ValueError):
            apply()
        proof = dict(scope="s", assignment_id=rid, goal_id="audit",
                     reviewer=dict(native_id="auditor", session_id="session"),
                     input_id="input", input_sha256=review["prompt_hash"],
                     result_sha256=hashlib.sha256(marker.encode()).hexdigest(),
                     terminal_event_sha256="c"*64)
        proof["return_readback_sha256"] = guidance._hash(proof)
        job = dict(phase="accepted", scope="s", watch_intent="d"*64,
                   audit_owner=guidance._hash("owner"), reply_proof=proof,
                   audit_basis="e"*64, audit_exclusion="red",
                   separation_review=proof["result_sha256"],
                   attempts=[dict(work_key=["AUD","SYN-9"], assignment_id=rid,
                                  agent_id="auditor", accepted_id="input", prompt_hash=review["prompt_hash"])])
        with guidance._history(project) as db:
            db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
            db.execute("INSERT INTO dispatch VALUES ('audit',1,?)", (json.dumps(job),))
        with self.assertRaises(ValueError):
            self.record(review, executor="auditor", verifier="checker")
        result = self.record(review, executor="auditor", verifier="checker",
                             payload=dict(separation_review=proof["result_sha256"],
                                          return_readback_sha256=proof["return_readback_sha256"]))
        for change in (dict(separate_from="SYN-8"), dict(owner="auditor"), dict(basis_sha256="f"*64),
                       dict(brief="altered"), dict(review_assignment_id=identity)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                apply(**change)
        with patch.dict(os.environ, PASEO_AGENT_ID="other"), self.assertRaises(ValueError):
            apply()
        for k, value in (("audit_owner",guidance._hash("other")), ("watch_intent",None),
                         ("audit_exclusion","other"), ("audit_basis","f"*64), ("phase","sending")):
            with guidance._history(project) as db:
                db.execute("UPDATE dispatch SET body=?", (json.dumps(dict(job,**{k:value})),))
            with self.subTest(field=k), self.assertRaises(ValueError):
                apply()
        with guidance._history(project) as db:
            db.execute("INSERT INTO dispatch VALUES ('legacy',1,'{}')")
        with self.assertRaisesRegex(ValueError, "original dispatch"):
            apply()
        with guidance._history(project) as db:
            db.execute("DELETE FROM dispatch WHERE goal='legacy'")
        for field in ("input_id","result_sha256","return_readback_sha256","assignment_id",
                      "goal_id","scope","input_sha256","terminal_event_sha256"):
            changed = dict(proof)
            changed.pop("return_readback_sha256")
            changed[field] = None
            if field != "return_readback_sha256":
                changed["return_readback_sha256"] = guidance._hash(changed)
            with guidance._history(project) as db:
                db.execute("UPDATE dispatch SET body=?", (json.dumps(dict(job,reply_proof=changed)),))
            with self.subTest(field=field), self.assertRaises(ValueError):
                apply()
        # Change one fact at a time while preserving the outer receipt.
        def check_bad_review(attempt, reply):
            altered = dict(job, attempts=[attempt], reply_proof=reply)
            with guidance._history(project) as db:
                db.execute("UPDATE dispatch SET body=?", (json.dumps(altered),))
                payload = dict(separation_review=job["separation_review"],
                               return_readback_sha256=reply["return_readback_sha256"])
                db.execute("UPDATE results SET payload_hash=? WHERE assignment_id=?", (guidance._hash(payload), rid))
            with self.assertRaisesRegex(ValueError, "independent separation"):
                apply()

        attempt = job["attempts"][0]
        check_bad_review(dict(attempt, work_key=["DEV", "SYN-9"]), proof)
        check_bad_review(attempt, dict(proof, return_readback_sha256="0"*64))
        for field in ("input_sha256", "result_sha256", "terminal_event_sha256", "reviewer"):
            changed = dict(proof)
            changed.pop("return_readback_sha256")
            changed[field] = dict(native_id="owner") if field == "reviewer" else None
            changed["return_readback_sha256"] = guidance._hash(changed)
            with self.subTest(field=field):
                check_bad_review(dict(attempt, agent_id="owner") if field == "reviewer" else attempt, changed)
        with guidance._history(project) as db:
            db.execute("UPDATE dispatch SET body=?", (json.dumps(job),))
            db.execute("UPDATE results SET payload_hash='wrong' WHERE assignment_id=?", (rid,))
        with self.assertRaisesRegex(ValueError, "independent separation"):
            apply()
        with guidance._history(project) as db:
            payload = dict(separation_review=job["separation_review"],
                           return_readback_sha256=proof["return_readback_sha256"])
            db.execute("UPDATE results SET payload_hash=? WHERE assignment_id=?", (guidance._hash(payload), rid))
        self.assertTrue(apply()["separated"])
        self.assertFalse(apply()["separated"])
        with guidance._history(project) as db:
            db.execute("UPDATE reviewed_work SET receipt='changed'")
        self.assertTrue(unresolved("SYN-9"))
        with self.assertRaisesRegex(ValueError, "already used"):
            apply()
        with guidance._history(project) as db:
            db.execute("DELETE FROM reviewed_work")
        self.assertTrue(apply()["separated"])
        self.assertFalse(unresolved("SYN-9"))
        with guidance._history(project) as db:
            self.assertFalse(guidance.separated(db, identity, "wrong-prompt", "SYN-9"))
        self.assertTrue(unresolved("SYN-8"))
        self.assertIn(identity, guidance._inventory(self.root)["unclassified"])
        guidance.record(self.root, self.adverse(review, result, executor="auditor"))
        with guidance._history(project) as db:
            with self.assertRaisesRegex(ValueError, "independent separation"):
                guidance._reviewed_separation(db, rid, "SYN-9", job["audit_owner"], marker, "e"*64, "red")
        self.assertTrue(unresolved("SYN-9"))
        with self.assertRaises(ValueError):
            apply()
        with guidance._history(project) as db:
            self.assertEqual(db.execute("SELECT outcome FROM results WHERE assignment_id=?", (identity,)).fetchone(), ("failed",))

    def test_new_writer_requires_matching_role_and_ticket(self):
        for brief in ("No task metadata", "QA • SYN-3 • Reviewer", "DEV • x • Title"):
            with self.subTest(brief=brief), self.assertRaisesRegex(ValueError, "role and ticket"):
                self.prepare("bad", role="DEV", brief=brief)
        with guidance._history(guidance._config(self.root)[0]) as db:
            self.assertFalse(db.execute("SELECT 1 FROM pins").fetchall())

    def test_inventory_retains_adverse_reassessment(self):
        pin = self.prepare("old")
        result = guidance.record(self.root, self.receipt(pin))
        guidance.record(self.root, self.adverse(pin, result))
        proof = write(self.root / "inventory.json", dict(kind="inventory-work-v1"))
        proof.chmod(0o600)
        self.assertEqual(guidance.record(self.root, proof)["unclassified"], [pin["assignment_id"]])

    def test_direct_preview_never_exposes_a_second_order_after_failure(self):
        pin = self.prepare("prior", role="DEV", brief="DEV • SYN-3 • First")
        self.record(pin, outcome="failed")
        path = write(self.root / "preview.json", dict(goal_id="later", role="DEV", risk="routine",
                     operation="build", brief="DEV • SYN-3 • Correct"))
        from kontor_fleet import dispatch
        proposal = dispatch.direct_guidance(self.root, ROUTE, path)
        self.assertTrue(proposal["dispatch_required"])
        self.assertNotIn("prompt", proposal)
        with guidance._history(guidance._config(self.root)[0]) as db:
            self.assertEqual(db.execute("SELECT goal_id FROM pins").fetchall(), [("prior",)])
        self.assertEqual(dispatch.direct_guidance(self.root, ROUTE, path), proposal)
        guarded = dispatch.direct_guidance(self.root, ROUTE, path, issue=True)
        self.assertTrue(guarded["dispatch_required"])
        self.assertNotIn("prompt", guarded)

    def test_delayed_reservation_rechecks_advice_before_publication(self):
        pending = []
        fields = dict(goal_id="later", role="DEV", operation="build", risk="routine",
                      brief="DEV • SYN-3 • Later")
        guidance.prepare(self.root, ROUTE, write(self.root / "later.json", fields), reserve=pending)
        self.prepare("competing", role="DEV", brief="DEV • SYN-4 • Competing")
        with guidance._history(guidance._config(self.root)[0]) as db:
            with self.assertRaisesRegex(ValueError, "history changed"):
                pending[0](db)
            self.assertEqual(list(db.execute("SELECT goal_id FROM pins")), [("competing",)])

    def _legacy_writer(self, goal, brief):
        # A pre-validation ledger could contain a mismatched or untyped brief.
        scope = guidance._hash(self.original_scope())
        identity = guidance._hash([scope, goal])
        prompt = brief + "\n\nLegacy guidance"
        digest = hashlib.sha256(prompt.encode()).hexdigest()
        with guidance._history(guidance._config(self.root)[0]) as db:
            db.execute("INSERT INTO pins VALUES (?,?,?,?,?,?,?,?)",
                       (identity, scope, goal, guidance._hash(brief), 0, "c"*64, "guided", digest))
        return dict(assignment_id=identity, prompt=prompt)

    def test_mismatched_role_cannot_recover_a_different_family(self):
        brief = "BE-SWE • SYN-3 • Original assignment"
        pin = self._legacy_writer("mismatch", brief)
        proof = write(self.root / "mismatch.json", dict(
            kind="recover-work-v1", scope=self.original_scope(), assignment_id=pin["assignment_id"], goal_id="mismatch",
            brief=brief, prompt=pin["prompt"]))
        proof.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "Original role"):
            guidance.record(self.root, proof)
        data = json.loads(proof.read_text())
        data["scope"]["role"] = "BE-SWE"
        write(proof, data)
        with self.assertRaisesRegex(ValueError, "Original role"):
            guidance.record(self.root, proof)

    def test_inventory_lists_missing_evidence_without_disclosing_prompts(self):
        pins = [self.prepare(goal) for goal in ("lost", "unknown", "closed")]
        self.record(pins[0], outcome="failed")
        self.record(pins[2])
        proof = write(self.root / "inventory.json", dict(kind="inventory-work-v1"))
        proof.chmod(0o600)
        before = guidance._state_file(guidance._config(self.root)[0]).read_bytes()
        inventory = guidance.record(self.root, proof)
        self.assertEqual(inventory, dict(recorded=False, unclassified=sorted(
            pin["assignment_id"] for pin in pins[:2])))
        self.assertEqual(before, guidance._state_file(guidance._config(self.root)[0]).read_bytes())

    def test_recovery_cannot_invent_an_untyped_ticket(self):
        brief = "No task metadata"
        pin = self._legacy_writer("untyped", brief)
        proof = write(self.root / "untyped.json", dict(
            kind="recover-work-v1", scope=self.original_scope(), assignment_id=pin["assignment_id"], goal_id="untyped",
            brief=brief, prompt=pin["prompt"]))
        proof.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "no proven role"):
            guidance.record(self.root, proof)
        with guidance._history(guidance._config(self.root)[0]) as db:
            self.assertFalse(db.execute("SELECT * FROM pin_work").fetchall())

    def test_work_digest_survives_exact_replay_without_persisting_the_brief(self):
        brief = "DEV • SYN-7821 • Private job"
        pin = self.prepare("scope", role="DEV", brief=brief)
        project = guidance._config(self.root)[0]
        expected = (pin["assignment_id"], pin["prompt_hash"], guidance.work_hash("SWE", "SYN-7821"))
        with guidance._history(project) as db:
            self.assertEqual(db.execute("SELECT * FROM pin_work").fetchall(), [expected])
            self.assertNotIn("SYN-7821", str(list(db.iterdump())))
            db.execute("DROP TABLE pin_work")
        with self.assertRaises(ValueError):
            self.prepare("scope", role="DEV", brief=brief.replace("7821", "7822"))
        self.assertEqual(self.prepare("scope", role="DEV", brief=brief), pin)
        with guidance._history(project) as db:
            self.assertEqual(db.execute("SELECT * FROM pin_work").fetchall(), [expected])
            db.execute("UPDATE pin_work SET work_hash=?", ("a"*64,))
        with self.assertRaisesRegex(ValueError, "scope changed"):
            self.prepare("scope", role="DEV", brief=brief)

    def test_pin_reuses_original_history_and_stores_no_prose(self):
        first = self.prepare("first", {**ROUTE, "receipt": {"ignored": "do not send"}})
        self.assertEqual(
            self.requests[-1].keys(),
            set(ROUTE)
            | {
                "project",
                "goal_id",
                "role",
                "operation",
                "risk",
                "brief",
                "settings",
                "history",
                "trial_pending",
            },
        )
        self.assertEqual(self.requests[-1]["settings"], {})
        self.assertRegex(self.requests[-1]["project"], "^[a-f0-9]{64}$")
        recorded = self.record(first)
        self.assertTrue(recorded["recorded"])
        self.assertEqual(
            recorded["evidence_hash"],
            hashlib.sha256((self.root / "proof.json").read_bytes()).hexdigest(),
        )
        self.assertFalse(self.record(first)["recorded"])
        self.assertEqual(first, self.prepare("first"))
        self.assertEqual(self.requests[-1]["history"], [])
        second = self.prepare("second")
        self.assertEqual(
            self.requests[-1]["history"],
            [
                {
                    "profile": first["profile"],
                    "goal_id": "first",
                    "level": "guided",
                    "outcome": "verified",
                    "evidence_hash": recorded["evidence_hash"],
                }
            ],
        )
        self.assertEqual(second["level"], "structured")
        with self.assertRaises(guidance.GuidanceError):
            self.prepare("first", brief="Another brief")
        self.override["profile"] = "e" * 64
        with self.assertRaises(guidance.GuidanceError):
            self.prepare("first")
        folder = self.state / "kontor/guidance"
        (database,) = folder.iterdir()
        self.assertEqual(folder.stat().st_mode & 0o777, 0o700)
        self.assertEqual(database.stat().st_mode & 0o777, 0o600)
        for marker in (b"Private brief", b"Generated-only text", b"private-proof-", b"reviewer"):
            self.assertNotIn(marker, database.read_bytes())

    def test_last_twenty_completed_oldest_first_and_frozen_on_retry(self):
        pins = [self.prepare(f"g{idx}") for idx in range(23)]
        for pin in reversed(pins[1:]):
            self.record(pin, "inconclusive")
        current = self.prepare("new")
        history = self.requests[-1]["history"]
        self.assertEqual([item["goal_id"] for item in history], [f"g{i}" for i in range(20, 0, -1)])
        self.record(pins[0], "failed")
        self.assertEqual(current, self.prepare("new"))
        self.assertEqual(self.requests[-1]["history"], history)

    def test_scope_is_project_and_route_specific(self):
        first = self.prepare("one")
        self.record(first, "intervention")
        self.entry.write_text(PROJECT.replace("a: org/a, b: org/b", "b: org/b, a: org/a"))
        self.assertEqual(first, self.prepare("one"))
        for key, value in dict(
            model="other",
            provider="other",
            effort=None,
            policy_hash="d" * 64,
            binding_key="advisor/review",
        ).items():
            self.assertNotEqual(
                first["assignment_id"], self.prepare("one", {**ROUTE, key: value})["assignment_id"]
            )
            self.assertFalse(self.requests[-1]["history"])
        for key, value in dict(operation="check", role="reviewer", risk="consequential").items():
            self.prepare("two", **{key: value})
            self.assertFalse(self.requests[-1]["history"])
        self.tooling.write_text("guidance: {minimum: guided, revision: 'r1', verified_streak: 4}\n")
        self.prepare("three")
        self.assertEqual(
            self.requests[-1]["settings"], dict(minimum="guided", revision="r1", verified_streak=4)
        )
        self.assertFalse(self.requests[-1]["history"])
        self.tooling.write_text("schema_version: 1\n")
        self.prepare("four")
        self.assertEqual(self.requests[-1]["history"][0]["outcome"], "intervention")
        self.entry.write_text(PROJECT.replace("org/a", "org/other"))
        self.prepare("five")
        self.assertFalse(self.requests[-1]["history"])
        with self.assertRaises(guidance.GuidanceError):
            self.record(first)

    def test_only_matching_independent_evidence_and_exact_replay(self):
        one = self.prepare("one")
        two = self.prepare("two")
        for change in (
            {"verifier": "WORKER"},
            {"outcome": "done"},
            {"payload": {}},
            {"assignment_id": "e" * 64},
        ):
            with self.assertRaises(guidance.GuidanceError):
                self.record(one, **change)
        result = self.receipt(one)
        proof = self.root / "proof.json"
        for broken in ("", "unrelated", "{}", '{"executor":"worker","executor":"other"}'):
            proof.write_text(broken)
            with self.assertRaises(guidance.GuidanceError):
                guidance.record(self.root, result)
        for key, value in (
            ("assignment_id", two["assignment_id"]),
            ("executor", "other"),
            ("verifier", "other"),
            ("outcome", "failed"),
        ):
            self.receipt(one)
            write(proof, {**json.loads(proof.read_text()), key: value})
            with self.assertRaises(guidance.GuidanceError):
                guidance.record(self.root, result)
        self.assertTrue(self.record(one, payload={"a": 1, "b": 2})["recorded"])
        with self.assertRaises(guidance.GuidanceError):
            self.record(one, "failed")
        with self.assertRaises(guidance.GuidanceError):
            self.record(two, payload={"b": 2, "a": 1})
        self.assertTrue(self.record(two, "failed")["recorded"])

    def test_simultaneous_replays_have_one_effect(self):
        result = self.receipt(self.prepare("one"))
        with ThreadPoolExecutor(max_workers=5) as pool:
            receipts = list(pool.map(lambda _: guidance.record(self.root, result), range(5)))
        self.assertEqual(sum(r["recorded"] for r in receipts), 1)
        self.prepare("next")
        self.assertEqual(len(self.requests[-1]["history"]), 1)

    def test_only_one_final_result_across_concurrent_route_changes(self):
        attempts = [self.prepare("same", {**ROUTE, "model": model}) for model in ("left", "right")]
        results = [
            self.receipt(pin, prefix=str(i), payload={"check": i}) for i, pin in enumerate(attempts)
        ]

        def submit(path):
            try:
                return guidance.record(self.root, path)["recorded"]
            except guidance.GuidanceError as exc:
                self.assertIn("goal already", str(exc))
                return False

        with ThreadPoolExecutor(max_workers=2) as pool:
            winners = list(pool.map(submit, results))
        self.assertEqual(sum(winners), 1)
        self.assertFalse(guidance.record(self.root, results[winners.index(True)])["recorded"])
        with self.assertRaisesRegex(guidance.GuidanceError, "goal already"):
            self.record(self.prepare("same", role="reviewer"), "inconclusive")

    def test_defaults_keep_existing_pin_and_invalid_types_reach_native_validation(self):
        pin = self.prepare("first")
        self.record(pin)
        self.tooling.write_text("guidance: {minimum: minimal, revision: '1', verified_streak: 2}")
        self.assertEqual(self.prepare("first"), pin)
        self.assertEqual(self.prepare("second")["sample_count"], 1)
        self.tooling.write_text("guidance: {minimum: minimal, revision: 1, verified_streak: 2.0}")
        self.prepare("invalid")
        sent = self.requests[-1]["settings"]
        self.assertIs(type(sent["verified_streak"]), float)
        self.assertIs(type(sent["revision"]), int)

    def test_single_trial_pending_and_replay_after_resolution(self):
        with ThreadPoolExecutor(max_workers=4) as pool:
            pins = list(pool.map(self.prepare, (f"eligible-{i}" for i in range(4))))
        (minimal,) = [pin for pin in pins if pin["level"] == "minimal"]
        guided = [pin for pin in pins if pin["level"] == "guided"]
        self.assertEqual(len(guided), 3)
        self.assertEqual(self.prepare("eligible-other", role="reader")["level"], "minimal")
        self.assertEqual(self.prepare(minimal["goal_id"]), minimal)
        self.record(minimal, "inconclusive")
        self.assertEqual(self.prepare(guided[0]["goal_id"]), guided[0])
        self.assertEqual(self.prepare("eligible-fresh")["level"], "minimal")
        fallback = self.prepare("eligible-fresh", {**ROUTE, "model": "other"})
        self.record(fallback)
        self.assertEqual(self.prepare("eligible-next")["level"], "minimal")

    def test_oversized_and_invalid_evidence_cannot_consume_pin(self):
        pin = self.prepare("bounded")
        result = self.receipt(pin)
        proof = self.root / "proof.json"
        with proof.open("ab") as file:
            file.write(b" " * (1024 * 1024))
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, result)
        for payload in ([], "text", {"value": float("nan")}, {"value": float("inf")}):
            with self.assertRaises(guidance.GuidanceError):
                self.record(pin, payload=payload)
        self.assertTrue(self.record(pin)["recorded"])

    def test_malformed_responses_are_never_pinned(self):
        for key, value in (
            ("profile", "invalid"),
            ("prompt_hash", "0" * 64),
            ("goal_id", "other"),
            ("level", "bypass"),
            ("proposal_only", False),
            ("native_actuation_authorized", True),
        ):
            self.override = {key: value}
            with self.assertRaises(guidance.GuidanceError):
                self.prepare("one")
        self.override = {}
        self.assertEqual(self.prepare("one", brief="Modified")["sample_count"], 0)

    def test_refuse_invalid_or_ambiguous_provenance(self):
        for text in (
            "guidance: null",
            "guidance: {revision: a, revision: b}",
            "guidance: {revision: 2026-01-01}",
        ):
            self.tooling.write_text(text)
            with self.assertRaises(guidance.GuidanceError):
                self.prepare("one")
        self.tooling.unlink()
        pin = self.prepare("one")
        result = self.receipt(pin)
        proof = self.root / "proof.json"
        proof.rename(self.root / "outside")
        proof.symlink_to(self.root / "outside")
        with self.assertRaises(guidance.GuidanceError):
            guidance.record(self.root, result)
        (db,) = (self.state / "kontor/guidance").iterdir()
        db.chmod(0o644)
        with self.assertRaises(guidance.GuidanceError):
            self.prepare("other")

    def test_do_not_release_slot_while_continuation_is_unsettled(self):
        pin = self.prepare("paused")
        project = guidance._config(self.root)[0]
        with guidance._history(project) as db:
            db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY, body TEXT)")
            db.execute(
                "INSERT INTO dispatch VALUES ('paused', ?)", (json.dumps(dict(phase="resuming")),)
            )
        with self.assertRaisesRegex(guidance.GuidanceError, "reserved continuation"):
            self.record(pin)
        with guidance._history(project) as db:
            db.execute("UPDATE dispatch SET body=?", (json.dumps(dict(phase="accepted")),))
        self.assertTrue(self.record(pin)["recorded"])

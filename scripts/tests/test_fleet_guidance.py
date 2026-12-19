"""Verify guidance replay and independent receipts without a provider or daemon."""

from __future__ import annotations

import hashlib
import json
import os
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
        self.root = Path(directory.name)
        self.entry = self.root / "orchestration/orchestration.yml"
        self.entry.parent.mkdir()
        self.entry.write_text(PROJECT)
        self.tooling = self.entry.with_name("tooling.yml")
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

"""Historical input discovery uses the ledger's order, never a cross product."""
import json
import sqlite3
import unittest
from unittest.mock import patch

from kontor_fleet import delivery, guidance, integration, successor


class RejectedInputs(unittest.TestCase):
    """Small private histories with the actual plan and writer validators."""

    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE dispatch(goal TEXT PRIMARY KEY, body TEXT);
            CREATE TABLE pins(goal_id TEXT, assignment_id TEXT PRIMARY KEY);
            CREATE TABLE results(sequence INTEGER PRIMARY KEY, assignment_id TEXT,
                outcome TEXT, evidence_hash TEXT, payload_hash TEXT);
        """)
        self.enterContext(patch.object(integration, "_check_ref"))
        self.token = dict(id="a"*64, task="SYN-2", component="bundle")
        self.proof = dict(failed_assignment_id="b"*64, evidence="c"*64)

    def plan(self, **edges):
        self.parts = {}
        for index, (name, deps) in enumerate(edges.items()):
            self.parts[name] = dict(
                dependencies=deps, common=name, origin=f"git@example.org:example/{name}.git",
                branch="topic", upstream="refs/remotes/origin/main",
                checkout=dict(common=name, directory=[index], branch="topic",
                              git_dir=name + "/worktrees/topic"),
                cwd="/work/"+name, workspace_id="w-"+name, baseline="0"*40)
        self.terms = dict(owner="owner", tasks={"SYN-2": self.parts["base"]})
        plan = dict(owner="owner", authorization="d"*64, result="e"*64, parts=self.parts)
        extension = dict(authorization=plan["authorization"], components={"SYN-2": plan})
        integration.validate(self.terms, extension)
        self.record = dict(terms=self.terms, lifecycle=extension)

    def writer(self, name, key, *, inputs=None, valid=True, revision=None):
        part = self.parts[name]
        revision = revision or guidance._hash(key)[:40]
        value = dict(writer=guidance._hash(["writer", key]),
                     evidence=guidance._hash(["receipt", key]), revision=revision)
        settled = dict(revision=revision)
        if inputs is not None:
            settled["combination"] = dict(
                component=name, repository=part["origin"], result="e"*64,
                revision=revision, inputs=inputs, generated="f"*64)
        token = dict(self.token, component=None if name == "base" else name,
                     checkout=part["checkout"], settled=settled,
                     terms_hash=guidance._hash(self.terms) if valid else "0"*64)
        attempt = dict(assignment_id=value["writer"], accepted_id=key, work_key=["SWE", "SYN-2"])
        row = dict(delivery=token, phase="accepted", attempts=[attempt])
        self.db.execute("INSERT INTO dispatch VALUES(?,?)", (key, json.dumps(row)))
        self.db.execute("INSERT INTO pins VALUES(?,?)", (key, value["writer"]))
        self.db.execute("INSERT INTO results VALUES(NULL,?,'verified',?,?)", (
            value["writer"], value["evidence"], guidance._hash(dict(revision=revision))))
        return value

    def fail(self):
        self.db.execute("INSERT INTO results VALUES(NULL,?,'failed',?,NULL)",
                        (self.proof["failed_assignment_id"], self.proof["evidence"]))
        self.db.commit()

    def candidates(self):
        return successor._rejected_pairs(
            self.db, self.record, self.token, self.proof, self.parts["bundle"])

    def test_independent_inputs_are_ordered_snapshots(self):
        self.plan(base=[], assets=[], bundle=["base", "assets"])
        a, b = self.writer("base", "a"), self.writer("assets", "b")
        c, d = self.writer("base", "c"), self.writer("assets", "d")
        self.fail()
        self.writer("assets", "too-late")
        self.db.execute("PRAGMA query_only=ON")
        self.assertCountEqual(self.candidates(), [
            dict(base=a, assets=b), dict(base=c, assets=b), dict(base=c, assets=d)])

    def test_transitive_input_must_match_its_sealed_ancestors(self):
        self.plan(base=[], middle=["base"], bundle=["middle"])
        a = self.writer("base", "a")
        b = self.writer("middle", "b", inputs=dict(base=a))
        c = self.writer("base", "c")
        d = self.writer("middle", "d", inputs=dict(base=c))
        self.fail()
        self.assertCountEqual(self.candidates(), [dict(base=a, middle=b), dict(base=c, middle=d)])

    def test_ineligible_earlier_writer_does_not_poison_later_evidence(self):
        self.plan(base=[], bundle=["base"])
        self.writer("base", "unrelated-approval", valid=False)
        good = self.writer("base", "valid")
        self.fail()
        self.assertEqual(self.candidates(), [dict(base=good)])

    def test_same_revision_has_one_render_after_authentication(self):
        self.plan(base=[], bundle=["base"])
        a = self.writer("base", "a")
        b = self.writer("base", "b", revision=a["revision"])
        self.fail()
        with patch.object(successor, "validate_input", wraps=successor.validate_input) as validate:
            candidate, = self.candidates()
        self.assertIn(candidate["base"], (a, b))
        self.assertEqual(validate.call_count, 2)

    def test_receipt_and_current_checkout_still_required(self):
        self.plan(base=[], bundle=["base"])
        self.writer("base", "a")
        self.fail()
        with patch.object(integration, "_check_ref", side_effect=delivery.Hold("checkout_changed", "Stop")):
            with self.assertRaisesRegex(delivery.Hold, "checkout_changed"):
                self.candidates()
        self.proof["evidence"] = "0"*64
        with self.assertRaisesRegex(delivery.Hold, "combination_changed"):
            self.candidates()

    def test_no_incomplete_or_unbound_middle(self):
        self.plan(base=[], middle=["base"], bundle=["middle"])
        a = self.writer("base", "a")
        self.writer("middle", "b", inputs=dict(base=dict(a, evidence="0"*64)))
        self.fail()
        with self.assertRaisesRegex(delivery.Hold, "combination_changed"):
            self.candidates()

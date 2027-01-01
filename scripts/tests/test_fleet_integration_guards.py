"""Adversarial acceptance cases on isolated reservations only."""

import json
import sqlite3
import unittest
from unittest.mock import patch

import test_fleet_components as components
from kontor_fleet import delivery, integration, lead_goal, successor


class IntegrationGuards(unittest.TestCase):
    def setUp(self):
        self.x = x = components.Components()
        x.setUp()
        self.addCleanup(x.doCleanups)

    def test_unrelated_tree(self):
        x = self.x
        proof = x.build()
        h = x.h
        base = x.advance("unrelated")
        h.git_at(h.cwd, "reset", "--keep", base)
        before = x.counts()
        files = x.files("misidentified", follows=dict(proof, base=base))
        self.assertEqual(
            delivery.preflight(h.root, components.BIND, *files).get("reason"),
            "checkpoint_mismatch",
        )
        self.assertEqual(x.counts(), before)

    def test_publication_source(self):
        x = self.x
        proof = x.build()
        head = x.h.git_at(x.h.cwd, "rev-parse", "HEAD")
        with self.assertRaisesRegex(ValueError, "repository_mismatch"):
            lead_goal.release_check(
                x.c.watch,
                components.TASK,
                head,
                proof["checks"],
                source=x.h.cwd,
                repository="example/different",
            )

    def test_shared_identity(self):
        # In-memory query fixture isolates actor separation after role PASS validation.
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.execute("CREATE TABLE dispatch(goal TEXT PRIMARY KEY, body TEXT)")
        db.execute("CREATE TABLE pins(goal_id TEXT, assignment_id TEXT)")
        writer = "a" * 64
        token = dict(id="d", task="x")
        state = dict(delivery=token, attempts=[dict(assignment_id=writer)])
        db.execute("INSERT INTO dispatch VALUES('build', ?)", (json.dumps(state),))
        db.execute("INSERT INTO pins VALUES('build', ?)", (writer,))

        def check(auditor):
            for role, agent in (("QA", "one"), ("AUD", auditor)):
                review = dict(role=role, builder="builder", revision="c", writer=writer)
                state = dict(delivery=dict(token, review=review),
                             attempts=[dict(agent_id=agent, assignment_id=role)])
                db.execute("INSERT OR REPLACE INTO dispatch VALUES(?, ?)", (role, json.dumps(state)))
            return successor.checks(db, token, writer, "builder", "lead", "c", {})

        with (
            patch("kontor_fleet.dispatch._settled_unsent", return_value=False),
            patch.object(lead_goal, "_outcome", return_value="verified"),
            patch.object(lead_goal, "_unproven", return_value=None),
        ):
            with self.assertRaisesRegex(ValueError, "check_unproven"):
                check("one")
            self.assertEqual(check("two"), {"QA": "QA", "AUD": "AUD"})

    def test_drift(self):
        x = self.x
        proof = x.build()
        altered = False

        def adapter(*args):
            report = x.adapter(*args)
            if altered and report["outputs"]:
                report["outputs"]["cli"][".agents/skills/check/SKILL.md"] = "0" * 40
            return report

        with (
            patch.object(integration, "adapter", adapter),
            patch.object(integration, "project_config", return_value=x.h.root),
        ):
            self.assertEqual(x.c.plan(x.order)["status"], "active")
            files = x.files("companion", "cli")
            self.assertEqual(x.h.deliver(*files)["status"], "accepted")
            rev = x.h.git_at(x.h.cwd, "rev-parse", "HEAD")
            x.render(rev)
            other = x.settle("companion", x.cli)
            checks = proof["checks"] + other["checks"]
            self.assertEqual(x.publish("module", checks)["status"], "verified")
            altered = True
            with self.assertRaisesRegex(ValueError, "combination_changed"):
                x.publish("module", checks)


class UnsentReview(unittest.TestCase):
    def test_failed_reservation_does_not_dispute_later_pass(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE dispatch(goal TEXT, body TEXT);
            CREATE TABLE pins(goal_id TEXT, assignment_id TEXT, prompt_hash TEXT);
            CREATE TABLE results(assignment_id TEXT, outcome TEXT);
            CREATE TABLE reassessments(assignment_id TEXT);
            CREATE TABLE review_measures(assignment_id TEXT, verdict TEXT);
        """)
        for name, outcome in (("unused", "failed"), ("qa", "verified"), ("audit", "verified")):
            body = dict(delivery=dict(review=dict(writer="writer")), phase="accepted")
            db.execute("INSERT INTO dispatch VALUES (?, ?)", (name, json.dumps(body)))
            db.execute("INSERT INTO pins VALUES (?, ?, ?)", (name, name, "prompt"))
            db.execute("INSERT INTO results VALUES (?, ?)", (name, outcome))
            if outcome == "verified":
                db.execute("INSERT INTO review_measures VALUES (?, 'pass')", (name,))

        def check(disputed, phase="placing", **changes):
            attempt = dict(assignment_id="unused", prompt_hash="prompt")
            attempt.update(changes)
            state = dict(delivery=dict(review=dict(writer="writer")), phase=phase, attempts=[attempt])
            db.execute("UPDATE dispatch SET body=? WHERE goal='unused'", (json.dumps(state),))
            self.assertEqual(successor.disputed_input(db, "writer"), disputed)

        check(True, phase="sending")
        check(True, accepted_id="issued")
        check(True, prompt_hash="different")
        check(True, assignment_id="different")
        check(False)
        check(False, phase="capacity")
        db.execute("UPDATE results SET outcome='intervention' WHERE assignment_id='unused'")
        check(True)
        db.execute("UPDATE results SET outcome='failed' WHERE assignment_id='unused'")
        db.execute("UPDATE review_measures SET verdict='reject' WHERE assignment_id='qa'")
        check(True)
        db.execute("UPDATE review_measures SET verdict='pass'")
        db.execute("INSERT INTO reassessments VALUES ('unused')")
        check(True)

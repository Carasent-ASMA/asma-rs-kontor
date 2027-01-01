"""Adversarial acceptance cases on isolated reservations only."""

import json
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
        rows = []
        for role in ("QA", "AUD"):
            token = dict(
                id="d",
                task="x",
                review=dict(role=role, builder="builder", revision="c"),
            )
            rows.append(
                (
                    role,
                    json.dumps(
                        dict(
                            delivery=token,
                            attempts=[dict(agent_id="one", assignment_id=role)],
                        )
                    ),
                )
            )

        class DB:
            def execute(self, query, args):
                assert "SELECT goal, body FROM dispatch" in query
                return rows

        with (
            patch("kontor_fleet.dispatch._settled_unsent", return_value=False),
            patch.object(lead_goal, "_outcome", return_value="verified"),
            patch.object(lead_goal, "_unproven", return_value=None),
        ):
            with self.assertRaisesRegex(ValueError, "check_unproven"):
                successor.checks(
                    DB(), dict(id="d", task="x"), "writer", "builder", "lead", "c", {}
                )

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

"""The plan commands of the shared workflow program."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "workflow/skills/epic-orchestration/scripts"
VALIDATOR = SCRIPTS / "kontor_fleet/plan_graph.py"


def plan_text() -> str:
    return (
        "---\ngoal: A verifiable outcome\norchestration: paseo\n---\n"
        "# Example\n\n## 2. Implementation Steps\n\n"
        "| Task | Description | Closure condition |\n|---|---|---|\n"
        "| T-01 | Deliver outcome | Outcome verified |\n\n"
        "### 2.5 Dependency Graph and Waves\n\n"
        "```plan-graph\n"
        '{"schema_version":1,"epic":{"jira":"DEMO-100","kontor_id":null},'
        '"tasks":[{"id":"T-01","title":"Outcome T-01","phase":"Phase 1",'
        '"jira":"DEMO-101","kontor_id":null,"depends_on":[]}],'
        '"external_fences":[]}\n'
        "```\n\n"
        "<!-- plan-graph:derived:start -->\n"
        "<!-- plan-graph:derived:end -->\n"
    )


class PlanCommandTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.config = self.root / "config"
        (self.config / "orchestration").mkdir(parents=True)
        (self.config / "orchestration/orchestration.yml").write_text(
            "schema_version: 1\n"
            "fleet: orchestration/missing-fleet.yml\n"
            "project:\n"
            "  key: DEMO\n"
            "  tracker:\n"
            "    project_key: DEMO\n",
            encoding="utf-8",
        )
        self.plan = self.root / "plan.md"
        self.plan.write_text(plan_text(), encoding="utf-8")
        result = self.run_plan_graph(
            "--project-key", "DEMO", "sync", "--", str(self.plan)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def env(self, extra=None):
        env = {
            key: value
            for key, value in os.environ.items()
            if key not in ("GIT_EDITOR", "KONTOR_CONFIG_DIR", "KONTOR_CONFIG_FILE")
        }
        env["PYTHONPATH"] = str(SCRIPTS)
        env.update(extra or {})
        return env

    def run_plan_graph(self, *arguments, cwd=None):
        return subprocess.run(
            [sys.executable, "-B", str(VALIDATOR), *arguments],
            cwd=cwd or self.root,
            env=self.env(),
            capture_output=True,
            text=True,
            check=False,
        )

    def run_fleet(self, *arguments, cwd=None, env=None):
        return subprocess.run(
            [sys.executable, "-B", "-m", "kontor_fleet", *arguments],
            cwd=cwd or self.root,
            env=self.env(env),
            capture_output=True,
            text=True,
            check=False,
        )

    def test_key_comes_from_the_config_folder_without_reading_the_fleet(self):
        result = self.run_fleet(
            "--config-dir", str(self.config), "plan", "validate", str(self.plan)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PASS", result.stdout)
        result = self.run_fleet(
            "plan",
            "validate",
            "--config-dir",
            str(self.config),
            str(self.plan),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PASS", result.stdout)

    def test_project_key_wins_and_can_stand_without_a_config_folder(self):
        result = self.run_fleet(
            "plan",
            "validate",
            "--config-dir",
            str(self.config),
            "--project-key",
            "OTHER",
            str(self.plan),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("expected confirmed OTHER key", result.stderr)
        result = self.run_fleet(
            "plan", "validate", "--project-key", "DEMO", str(self.plan)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_fleet(
            "--project-key", "DEMO", "plan", "validate", str(self.plan)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        for between in (("--project-key", "DEMO"), ("--config-dir", str(self.config))):
            result = self.run_fleet("plan", *between, "validate", str(self.plan))
            self.assertEqual(result.returncode, 0, result.stderr)
            result = self.run_fleet(*between, "plan", *between, "validate", str(self.plan))
            self.assertEqual(result.returncode, 1, result.stdout)
            self.assertIn("Specify one selector.", result.stderr)
        result = self.run_fleet(
            "plan", "validate", str(self.plan), env={"KONTOR_CONFIG_DIR": str(self.config)}
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PASS", result.stdout)

    def test_plan_commands_share_the_validator_answers_and_write_sync(self):
        copy = self.root / "copy.md"
        copy.write_bytes(self.plan.read_bytes())
        validate = self.run_fleet(
            "--config-dir",
            str(self.config),
            "plan",
            "validate",
            "--require-bindings",
            str(copy),
        )
        self.assertEqual(validate.returncode, 0, validate.stderr)
        self.assertIn("PASS", validate.stdout)
        for command in ("export", "render"):
            direct = self.run_plan_graph(
                "--project-key", "DEMO", command, "--", str(copy)
            )
            shared = self.run_fleet(
                "--config-dir",
                str(self.config),
                "plan",
                command,
                str(copy),
            )
            self.assertEqual(shared.returncode, 0, shared.stderr)
            self.assertEqual(shared.stdout, direct.stdout)
            self.assertEqual(shared.stderr, direct.stderr)
        broken = copy.read_text(encoding="utf-8").replace("wave 0", "wave 9")
        copy.write_text(broken, encoding="utf-8")
        synced = self.run_fleet(
            "--config-dir", str(self.config), "plan", "sync", str(copy)
        )
        self.assertEqual(synced.returncode, 0, synced.stderr)
        self.assertEqual(copy.read_bytes(), self.plan.read_bytes())
        self.assertIn(f"Synced derived view: {copy}", synced.stdout)

    def test_check_changes_reads_staged_plans_with_the_config_key(self):
        repo = self.root / "repo"
        repo.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=repo, env=self.env(), check=True)
        subprocess.run(
            ["git", "config", "user.name", "Fixture"],
            cwd=repo,
            env=self.env(),
            check=True,
        )
        subprocess.run(
            ["git", "config", "user.email", "fixture@example.invalid"],
            cwd=repo,
            env=self.env(),
            check=True,
        )
        plan = repo / "_docs/plans/plan-demo.md"
        plan.parent.mkdir(parents=True)
        plan.write_text(self.plan.read_text(encoding="utf-8"), encoding="utf-8")
        subprocess.run(
            ["git", "add", "."], cwd=repo, env=self.env(), check=True
        )
        staged = self.run_fleet(
            "--config-dir",
            str(self.config),
            "plan",
            "check-changes",
            "--staged",
            cwd=repo,
        )
        self.assertEqual(staged.returncode, 0, staged.stderr)
        self.assertIn("PASS _docs/plans/plan-demo.md", staged.stdout)
        plan.write_text("# lost graph\n", encoding="utf-8")
        subprocess.run(
            ["git", "add", "."], cwd=repo, env=self.env(), check=True
        )
        failed = self.run_fleet(
            "--config-dir",
            str(self.config),
            "plan",
            "check-changes",
            "--staged",
            cwd=repo,
        )
        self.assertEqual(failed.returncode, 1)
        self.assertIn("FAIL _docs/plans/plan-demo.md", failed.stderr)

    def test_a_missing_selection_or_key_is_one_refusal(self):
        result = self.run_fleet("plan", "validate", str(self.plan))
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(result.stderr.splitlines()), 1, result.stderr)
        self.assertEqual(result.stdout, "")
        empty = self.root / "empty"
        (empty / "orchestration").mkdir(parents=True)
        (empty / "orchestration/orchestration.yml").write_text(
            "schema_version: 1\nproject:\n  key: DEMO\n", encoding="utf-8"
        )
        result = self.run_fleet(
            "--config-dir", str(empty), "plan", "validate", str(self.plan)
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(result.stderr.splitlines()), 1, result.stderr)
        self.assertIn("project.tracker.project_key", result.stderr)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()

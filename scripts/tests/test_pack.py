"""Tests for the workflow pack render and check tool (ASMA-8567).

Run from the repository root:

    python3 -m unittest discover -s scripts/tests -v

The render tests use a disposable empty project. The check tests add the public
pack words plus a router, so a failure names only the injected defect. The ASMA
case is the repository's public schema fixture; it carries no private path.
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from datetime import date, timedelta
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
PACK = REPO_ROOT / "scripts" / "pack.py"
sys.path.insert(0, str(REPO_ROOT / "scripts"))
import pack  # noqa: E402
EXAMPLES = REPO_ROOT / "config" / "examples"
ASMA_FIXTURE = REPO_ROOT / "tests" / "fixtures" / "config" / "asma-orchestration.yml"
PUBLIC_DOCS = ("WORKFLOW.md", "GLOSSARY.md", "PRINCIPLES.md")


def clean_env(**overrides: str) -> dict[str, str]:
    env = {
        "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        "HOME": os.environ.get("HOME", "/tmp"),
        "LANG": os.environ.get("LANG", "C.UTF-8"),
    }
    env.update(overrides)
    return env


class YamlReaderTests(unittest.TestCase):
    def test_nested_hold_date_matches_the_text_reader(self) -> None:
        text = "---\nhold:\n  review_by: 2020-01-01\n---\n"
        with mock.patch.object(pack, "_pyyaml", None):
            expected = pack._frontmatter(text)
        self.assertEqual(json.loads(expected["hold"]), {"review_by": "2020-01-01"})
        self.assertEqual(pack._frontmatter(text), expected)

    def test_an_unindented_sequence_under_a_key_is_read(self) -> None:
        data = pack.load_yaml_text(
            "seats:\n"
            "- role_slot_id: lsa\n"
            "  role_code: LSA\n"
            "- role_slot_id: tpm\n"
            "  role_code: TPM\n"
        )
        self.assertEqual(
            [seat["role_slot_id"] for seat in data["seats"]], ["lsa", "tpm"]
        )
        self.assertEqual(data["seats"][0]["role_code"], "LSA")

    def test_an_indented_flow_sequence_under_a_key_is_read(self) -> None:
        data = pack.load_yaml_text("tags:\n  [one, two]\n")
        self.assertEqual(data["tags"], ["one", "two"])

    def test_an_unclosed_flow_sequence_is_refused(self) -> None:
        with self.assertRaises(pack.YamlError):
            pack.load_yaml_text("owner: [Platform Owner\n")

    def test_an_unclosed_quoted_scalar_is_refused(self) -> None:
        with self.assertRaises(pack.YamlError):
            pack.load_yaml_text("owner: 'Platform Owner\n")

    def test_an_unquoted_mapping_separator_is_refused_in_the_fallback(
        self,
    ) -> None:
        with mock.patch.object(pack, "_pyyaml", None):
            with self.assertRaises(pack.YamlError):
                pack.load_yaml_text("owner: Platform: Owner\n")

    def test_content_after_a_closing_quote_is_refused_in_the_fallback(
        self,
    ) -> None:
        with mock.patch.object(pack, "_pyyaml", None):
            with self.assertRaises(pack.YamlError):
                pack.load_yaml_text("owner: 'Platform' 'Owner'\n")

    def test_a_doubled_single_quote_is_read_in_the_fallback(self) -> None:
        with mock.patch.object(pack, "_pyyaml", None):
            data = pack.load_yaml_text("owner: 'It''s fine'\n")
        self.assertEqual(data["owner"], "It's fine")


    def test_pyyaml_is_preferred_when_available(self) -> None:
        fake = mock.Mock()
        fake.safe_load.return_value = {"from": "pyyaml"}
        fake.YAMLError = ValueError
        with mock.patch.object(pack, "_pyyaml", fake):
            data = pack.load_yaml_text("owner: fallback\n")
        self.assertEqual(data, {"from": "pyyaml"})
        fake.safe_load.assert_called_once_with("owner: fallback\n")

    def test_duplicate_mapping_keys_are_refused_in_the_fallback(self) -> None:
        with mock.patch.object(pack, "_pyyaml", None):
            with self.assertRaises(pack.YamlError):
                pack.load_yaml_text("owner: one\nowner: two\n")

    def test_yaml_1_1_booleans_are_read_in_the_fallback(self) -> None:
        with mock.patch.object(pack, "_pyyaml", None):
            data = pack.load_yaml_text(
                "a: yes\nb: no\nc: on\nd: off\n"
            )
        self.assertEqual(
            data, {"a": True, "b": False, "c": True, "d": False}
        )


class PackCase(unittest.TestCase):
    """Shared disposable config and project helpers."""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="pack-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)

    def run_pack(
        self,
        *arguments: str,
        env: dict[str, str] | None = None,
        cwd: Path | None = None,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(PACK), *arguments],
            cwd=cwd or REPO_ROOT,
            env=env or clean_env(),
            capture_output=True,
            text=True,
            check=False,
        )

    def config(self, asma: bool = False) -> Path:
        config = self.tmp / "config"
        shutil.copytree(EXAMPLES, config)
        if asma:
            shutil.copy(
                ASMA_FIXTURE, config / "orchestration" / "orchestration.yml"
            )
            tracker = config / "tracker" / "jira.yml"
            tracker.write_text(
                tracker.read_text(encoding="utf-8").replace(
                    "project_key: EXM", "project_key: ASMA"
                ),
                encoding="utf-8",
            )
        return config

    def project(self, config: Path, render: bool = True) -> Path:
        project = self.tmp / "project"
        project.mkdir()
        self.public_docs(project)
        self.router(project)
        if render:
            result = self.run_pack(
                "--config-dir", str(config), "render", str(project)
            )
            self.assertEqual(result.returncode, 0, result.stderr)
        return project

    def public_docs(self, project: Path) -> None:
        docs = project / "_docs"
        docs.mkdir()
        for name in PUBLIC_DOCS:
            shutil.copy(REPO_ROOT / "_docs" / name, docs / name)
        shutil.copytree(REPO_ROOT / "_docs" / "decisions", docs / "decisions")
        reference = Path("workflow/skills/epic-orchestration/references/fleet-selection.md")
        (project / reference).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(REPO_ROOT / reference, project / reference)

    def router(self, project: Path, extra: list[tuple[str, str]] | None = None) -> None:
        rows = [
            ("Workflow", "WORKFLOW.md"),
            ("Glossary", "GLOSSARY.md"),
            ("Principles", "PRINCIPLES.md"),
            ("Decisions", "decisions/README.md"),
            *(extra or []),
        ]
        rows += [(path.stem, str(path.relative_to(REPO_ROOT / "_docs")))
                 for path in sorted((REPO_ROOT / "_docs" / "decisions").glob("*.md"))
                 if path.name != "README.md"]
        lines = [
            "# Project documentation index",
            "",
            "| Document | Summary | Status | When to load |",
            "| --- | --- | --- | --- |",
        ]
        lines += [
            f"| [{title}]({path}) | {title} | Current | When needed |"
            for title, path in rows
        ]
        (project / "_docs" / "index.md").write_text(
            "\n".join(lines) + "\n", encoding="utf-8"
        )

    def write_doc(self, project: Path, relative: str, text: str) -> Path:
        path = project / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def plan_text(
        self,
        *,
        status: str = "Draft",
        tracker: str = "EXM-1",
        epic: str = "EXM-100",
        hold: str = "",
    ) -> str:
        graph = {
            "schema_version": 1,
            "epic": {"jira": epic, "kontor_id": None},
            "tasks": [
                {
                    "id": "TASK-001",
                    "title": "Do the thing",
                    "phase": "Phase 1",
                    "jira": tracker,
                    "kontor_id": None,
                    "depends_on": [],
                }
            ],
            "external_fences": [],
        }
        text = (
            "---\n"
            f"status: {status}\n"
            "orchestration: paseo\n"
            "---\n\n"
            "# A disposable plan\n\n"
            "## 2. Implementation Steps\n\n"
            "| Task | Tracker key | Description | Closure condition | Completed | Date |\n"
            "| --- | --- | --- | --- | --- | --- |\n"
            f"| TASK-001 | {tracker} | Do the thing | It is done | | |\n\n"
            "### 2.5 Dependency Graph and Waves\n\n"
            "```plan-graph\n"
            + json.dumps(graph, indent=2)
            + "\n```\n\n"
            "<!-- plan-graph:derived:start -->\n"
            "<!-- plan-graph:derived:end -->\n"
        )
        if hold:
            text += "\n## 8. Holds\n\n```yaml\n" + hold + "\n```\n"
        return text

    def add_plan(
        self, project: Path, config: Path, *, plan: str, relative: str
    ) -> Path:
        path = self.write_doc(project, relative, plan)
        sync = self.run_pack(
            "--config-dir",
            str(config),
            "sync",
            str(path),
            env=clean_env(KONTOR_CONFIG_DIR=str(config)),
        )
        self.assertEqual(sync.returncode, 0, sync.stderr)
        return path


class RenderTests(PackCase):
    def test_render_into_an_empty_project_succeeds(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        skill = project / ".github" / "skills" / "epic-orchestration" / "SKILL.md"
        self.assertTrue(skill.is_file())
        rendered = skill.read_text(encoding="utf-8")
        self.assertNotIn("{{", rendered)
        self.assertIn("example worktree add", rendered)
        self.assertEqual(
            (project / ".agents" / "skills" / "epic-orchestration" / "SKILL.md")
            .read_bytes(),
            skill.read_bytes(),
        )
        for resource in (
            "_docs/WORKFLOW.md",
            "_docs/GLOSSARY.md",
            "workflow/templates/plan.md",
            "config/examples/paseo-supervision.yml",
        ):
            self.assertTrue(
                (project / ".github" / "skills" / ".pack" / resource).is_file(),
                resource,
            )

    def test_task_review_route_for_lead_and_builder(self) -> None:
        """Follow the project entry point into both rendered skill trees."""
        config = self.config()
        project = self.project(config)
        template = REPO_ROOT / "workflow/templates/AGENTS.md"
        entry = pack._render_text(
            template.read_text(), pack.load_config(config).project, "AGENTS.md"
        )
        path = "skills/epic-orchestration/references/fleet-selection.md"
        self.assertIn(f"(.agents/{path}#review-cycles)", entry)
        guide = project / ".agents" / path
        self.assertEqual(guide.read_bytes(), (project / ".github" / path).read_bytes())
        section = guide.read_text().split("#### Review cycles\n")[1].split("\n#### ")[0]
        rules = " ".join(section.lower().split())
        for duty in (
            "before the first handoff", "same cause", "rejected revision",
            "different wording", "changed inputs", "low severity",
            "mandatory checks", "mutation", "independent verdict",
            "recover its answer", "proven unsent", "never spend twice",
            "wake or review date", "verify the advice and authority",
        ):
            self.assertIn(duty, rules)

    def test_render_accepts_the_asma_team_yaml_shapes(self) -> None:
        config = self.config()
        (config / "orchestration" / "team-shapes.yml").write_text(
            "seats:\n"
            "- role_slot_id: lsa\n"
            "  role_code: LSA\n"
            "tags:\n"
            "  [one, two]\n",
            encoding="utf-8",
        )
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_render_into_the_asma_fixture_succeeds(self) -> None:
        config = self.config(asma=True)
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        rendered = (
            project
            / ".github"
            / "skills"
            / "long-task-commit-checkpoints"
            / "SKILL.md"
        ).read_text(encoding="utf-8")
        self.assertNotIn("{{", rendered)
        self.assertIn("/ASMA-<number>-<slug>", rendered)

    def test_an_unfilled_placeholder_is_refused(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace("  owner: Platform Owner\n", ""), encoding="utf-8"
        )
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("owner", result.stderr)

    def test_a_null_parameter_is_refused(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace("    command: example\n", "    command:\n"),
            encoding="utf-8",
        )
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("project.cli.command", result.stderr)
        checked = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("project.cli.command", checked.stderr)

    def test_cli_alias_is_validated_while_other_cli_keys_are_ignored(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        original = orchestration.read_text(encoding="utf-8")
        verbs = "    verbs: [status, epic, task, git, fleet]\n"
        self.assertIn(verbs, original)
        orchestration.write_text(
            original.replace(verbs, verbs + "    alias: example-cli\n"),
            encoding="utf-8",
        )
        pack.load_config(config)
        orchestration.write_text(
            original.replace(
                verbs,
                verbs + "    alias: example-cli\n    future-key: {enabled: true}\n",
            ),
            encoding="utf-8",
        )
        pack.load_config(config)
        for alias in ["kontor", "Bad", "example_cli", "example cli", "a;rm", "a" * 33]:
            orchestration.write_text(
                original.replace(verbs, verbs + f"    alias: '{alias}'\n"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(pack.PackError, "project.cli.alias"):
                pack.load_config(config)
        orchestration.write_text(
            original.replace(verbs, verbs + "    alias: [example]\n"),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(pack.PackError, "project.cli.alias"):
            pack.load_config(config)

    def test_cli_env_file_is_validated_as_a_normal_relative_path(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        original = orchestration.read_text(encoding="utf-8")
        # Satisfy the unrelated optional nested blocks required by load_config
        # until the pre-existing schema/loader mismatch is resolved.
        original = original.replace(
            "  owner: Platform Owner\n",
            "  owner: Platform Owner\n  commit_message: {}\n  work_prompt: {}\n",
        )
        verbs = "    verbs: [status, epic, task, git, fleet]\n"
        self.assertIn(verbs, original)
        orchestration.write_text(
            original.replace(verbs, verbs + "    env_file: tools/cli/.env\n"),
            encoding="utf-8",
        )
        pack.load_config(config)
        for refused in [
            "''",
            "'/etc/login.env'",
            "'../login.env'",
            "'tools/../login.env'",
            "'tools/./login.env'",
            "'tools/login.env/'",
            "'tools//login.env'",
            "'tools\\\\login.env'",
            '"tools/\\tlogin.env"',
            "[tools/cli/.env]",
            "null",
        ]:
            orchestration.write_text(
                original.replace(verbs, verbs + f"    env_file: {refused}\n"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(pack.PackError, "project.cli.env_file"):
                pack.load_config(config)

    def test_an_unclosed_flow_sequence_is_refused(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace(
                "  owner: Platform Owner\n", "  owner: [Platform Owner\n"
            ),
            encoding="utf-8",
        )
        project = self.tmp / "project"
        project.mkdir()
        render = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertNotEqual(render.returncode, 0)
        diagnostic = (
            "while parsing a flow sequence"
            if pack._pyyaml is not None
            else "unclosed flow sequence"
        )
        self.assertIn(diagnostic, render.stderr)
        self.assertEqual(list(project.iterdir()), [])
        checked = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn(diagnostic, checked.stderr)

    def test_rendering_is_deterministic(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        project.mkdir()
        self.assertEqual(
            self.run_pack(
                "--config-dir", str(config), "render", str(project)
            ).returncode,
            0,
        )
        first = {
            path.relative_to(project).as_posix(): path.read_bytes()
            for path in sorted(project.rglob("*"))
            if path.is_file()
        }
        self.assertEqual(
            self.run_pack(
                "--config-dir", str(config), "render", str(project)
            ).returncode,
            0,
        )
        second = {
            path.relative_to(project).as_posix(): path.read_bytes()
            for path in sorted(project.rglob("*"))
            if path.is_file()
        }
        self.assertEqual(first, second)

    def test_the_project_mirror_is_invoked_when_present(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        project.mkdir()
        marker = project / "mirror-ran.txt"
        script = project / "_tools" / "scripts" / "check-codex-agent-config.py"
        script.parent.mkdir(parents=True)
        script.write_text(
            "from pathlib import Path\n"
            "Path('mirror-ran.txt').write_text('yes', encoding='utf-8')\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(marker.is_file())
        self.assertIn("project mirror passed", result.stdout)
        self.assertTrue(
            (project / ".agents" / "skills" / ".pack").is_dir()
        )
        self.assertFalse(
            (project / ".agents" / "skills" / "epic-orchestration").exists()
        )

    def test_a_mirror_refusal_restores_both_render_trees(self) -> None:
        config = self.config()
        project = self.project(config)
        extra = project / ".agents" / "skills" / "project-only" / "SKILL.md"
        extra.parent.mkdir(parents=True)
        extra.write_text("# Project-only skill\n", encoding="utf-8")
        before = self._tree_state(project)

        orchestration = config / "orchestration" / "orchestration.yml"
        orchestration.write_text(
            orchestration.read_text(encoding="utf-8").replace(
                "owner: Platform Owner", "owner: Other Example Owner"
            ),
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir", str(config), "render", str(project)
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(".agents-only skills", result.stderr)
        self.assertEqual(self._tree_state(project), before)

    def test_an_interrupt_restores_both_render_trees(self) -> None:
        config = self.config()
        project = self.project(config)
        before = self._tree_state(project)

        def interrupt_after_partial_mirror(project_root: Path) -> list[str]:
            partial = (
                project_root / ".agents" / "skills" / "partial" / "SKILL.md"
            )
            partial.parent.mkdir(parents=True, exist_ok=True)
            partial.write_text("# Partial mirror\n", encoding="utf-8")
            raise KeyboardInterrupt

        with (
            mock.patch.object(
                pack, "run_mirror", interrupt_after_partial_mirror
            ),
            self.assertRaises(KeyboardInterrupt),
        ):
            pack.render(project, pack.load_config(config))

        self.assertEqual(self._tree_state(project), before)

    def test_swap_interrupts_restore_an_existing_skills_tree(self) -> None:
        real_replace = os.replace
        scenarios = (
            "before-prior",
            "after-prior",
            "after-staged",
            "after-staged-and-restore",
        )

        for scenario in scenarios:
            with self.subTest(scenario=scenario):
                root = self.tmp / scenario
                config = root / "config"
                project = root / "project"
                shutil.copytree(EXAMPLES, config)
                project.mkdir(parents=True)
                self.public_docs(project)
                self.router(project)
                rendered = self.run_pack(
                    "--config-dir", str(config), "render", str(project)
                )
                self.assertEqual(rendered.returncode, 0, rendered.stderr)
                local = (
                    project
                    / ".github"
                    / "skills"
                    / "local-only"
                    / "SKILL.md"
                )
                local.parent.mkdir(parents=True)
                local.write_text("# Local only\n", encoding="utf-8")
                before = self._tree_state(project)
                skills_root = project / ".github" / "skills"

                def interrupt_swap(source: str | Path, target: str | Path) -> None:
                    source_path = Path(source)
                    target_path = Path(target)
                    prior_move = (
                        source_path == skills_root
                        and target_path.name == "prior-skills"
                    )
                    staged_move = (
                        source_path.name == "skills"
                        and source_path.parent.name.startswith(".pack-render-")
                        and target_path == skills_root
                    )
                    restore_move = (
                        source_path.name == "prior-skills"
                        and target_path == skills_root
                    )
                    if scenario == "before-prior" and prior_move:
                        raise KeyboardInterrupt
                    real_replace(source, target)
                    if scenario == "after-prior" and prior_move:
                        raise KeyboardInterrupt
                    if scenario in {
                        "after-staged",
                        "after-staged-and-restore",
                    } and staged_move:
                        raise KeyboardInterrupt
                    if scenario == "after-staged-and-restore" and restore_move:
                        raise KeyboardInterrupt

                with (
                    mock.patch.object(os, "replace", interrupt_swap),
                    self.assertRaises(KeyboardInterrupt),
                ):
                    pack.render(project, pack.load_config(config))

                self.assertEqual(self._tree_state(project), before)
                self.assertEqual(local.read_text(encoding="utf-8"), "# Local only\n")
                self.assertEqual(list(project.glob(".pack-render-*")), [])

    def test_swap_interrupts_leave_a_fresh_project_without_skills(self) -> None:
        real_replace = os.replace
        for scenario in ("before-staged", "after-staged"):
            with self.subTest(scenario=scenario):
                root = self.tmp / f"fresh-{scenario}"
                config = root / "config"
                project = root / "project"
                shutil.copytree(EXAMPLES, config)
                project.mkdir(parents=True)
                skills_root = project / ".github" / "skills"

                def interrupt_swap(source: str | Path, target: str | Path) -> None:
                    source_path = Path(source)
                    target_path = Path(target)
                    staged_move = (
                        source_path.name == "skills"
                        and source_path.parent.name.startswith(".pack-render-")
                        and target_path == skills_root
                    )
                    if scenario == "before-staged" and staged_move:
                        raise KeyboardInterrupt
                    real_replace(source, target)
                    if scenario == "after-staged" and staged_move:
                        raise KeyboardInterrupt

                with (
                    mock.patch.object(os, "replace", interrupt_swap),
                    self.assertRaises(KeyboardInterrupt),
                ):
                    pack.render(project, pack.load_config(config))

                self.assertFalse(skills_root.exists())
                self.assertFalse((project / ".agents" / "skills").exists())
                self.assertEqual(list(project.glob(".pack-render-*")), [])

    def test_a_partial_mirror_interrupt_leaves_a_fresh_project_empty(self) -> None:
        config = self.config()
        project = self.tmp / "fresh-partial-mirror"
        project.mkdir()

        def interrupt_after_partial_mirror(project_root: Path) -> list[str]:
            partial = (
                project_root / ".agents" / "skills" / "partial" / "SKILL.md"
            )
            partial.parent.mkdir(parents=True, exist_ok=True)
            partial.write_text("# Partial mirror\n", encoding="utf-8")
            raise KeyboardInterrupt

        self.assertFalse((project / ".github" / "skills").exists())
        self.assertFalse((project / ".agents" / "skills").exists())
        with (
            mock.patch.object(pack, "run_mirror", interrupt_after_partial_mirror),
            self.assertRaises(KeyboardInterrupt),
        ):
            pack.render(project, pack.load_config(config))

        self.assertFalse((project / ".github" / "skills").exists())
        self.assertFalse((project / ".agents" / "skills").exists())
        self.assertEqual(list(project.glob(".pack-render-*")), [])

    def test_a_successful_render_preserves_an_unrelated_local_skill(self) -> None:
        config = self.config()
        project = self.project(config)
        local = project / ".github" / "skills" / "local-only" / "SKILL.md"
        local.parent.mkdir(parents=True)
        local.write_text("# Local only\n", encoding="utf-8")
        orchestration = config / "orchestration" / "orchestration.yml"
        orchestration.write_text(
            orchestration.read_text(encoding="utf-8").replace(
                "owner: Platform Owner", "owner: Other Example Owner"
            ),
            encoding="utf-8",
        )

        pack.render(project, pack.load_config(config))

        self.assertEqual(local.read_text(encoding="utf-8"), "# Local only\n")

    def test_a_failed_restore_rename_keeps_the_original_backup(self) -> None:
        config = self.config()
        project = self.project(config)
        skills_root = project / ".github" / "skills"
        local = skills_root / "local-only" / "SKILL.md"
        local.parent.mkdir(parents=True)
        local.write_text("# Local only\n", encoding="utf-8")
        real_replace = os.replace

        def interrupt_then_fail_restore(
            source: str | Path, target: str | Path
        ) -> None:
            source_path = Path(source)
            target_path = Path(target)
            staged_move = (
                source_path.name == "skills"
                and source_path.parent.name.startswith(".pack-render-")
                and target_path == skills_root
            )
            restore_move = (
                source_path.name == "prior-skills"
                and target_path == skills_root
            )
            if restore_move:
                raise OSError("injected restore rename failure")
            real_replace(source, target)
            if staged_move:
                raise KeyboardInterrupt

        with (
            mock.patch.object(os, "replace", interrupt_then_fail_restore),
            self.assertRaisesRegex(
                pack.PackError, "render rollback failed; backups kept at "
            ) as caught,
        ):
            pack.render(project, pack.load_config(config))

        transaction = Path(str(caught.exception).split("backups kept at ", 1)[1])
        self.addCleanup(shutil.rmtree, transaction, ignore_errors=True)
        self.assertEqual(
            (transaction / "prior-skills/local-only/SKILL.md").read_text(
                encoding="utf-8"
            ),
            "# Local only\n",
        )
        self.assertTrue((transaction / "prior-mirror").is_dir())

    def test_missing_original_trees_fail_closed_and_keep_the_transaction(self) -> None:
        real_replace = os.replace
        cases = ("canonical", "mirror")
        for case in cases:
            with self.subTest(case=case):
                root = self.tmp / f"missing-original-{case}"
                config = root / "config"
                project = root / "project"
                shutil.copytree(EXAMPLES, config)
                project.mkdir(parents=True)
                self.public_docs(project)
                self.router(project)
                rendered = self.run_pack(
                    "--config-dir", str(config), "render", str(project)
                )
                self.assertEqual(rendered.returncode, 0, rendered.stderr)

                if case == "canonical":
                    skills_root = project / ".github" / "skills"

                    def lose_original(
                        source: str | Path, target: str | Path
                    ) -> None:
                        source_path = Path(source)
                        target_path = Path(target)
                        if (
                            source_path == skills_root
                            and target_path.name == "prior-skills"
                        ):
                            shutil.rmtree(source_path)
                            raise OSError("injected missing canonical tree")
                        real_replace(source, target)

                    context = mock.patch.object(os, "replace", lose_original)
                else:

                    def lose_original_mirror(project_root: Path) -> list[str]:
                        shutil.rmtree(project_root / ".agents" / "skills")
                        transaction = next(project_root.glob(".pack-render-*"))
                        shutil.rmtree(transaction / "prior-mirror")
                        raise KeyboardInterrupt

                    context = mock.patch.object(
                        pack, "run_mirror", lose_original_mirror
                    )

                expected = (
                    "original skills tree is unavailable for rollback"
                    if case == "canonical"
                    else "original mirror tree is unavailable for rollback"
                )
                with (
                    context,
                    self.assertRaisesRegex(
                        pack.PackError, "render rollback failed; backups kept at "
                    ) as caught,
                ):
                    pack.render(project, pack.load_config(config))

                self.assertIsNotNone(caught.exception.__cause__)
                self.assertIn(expected, str(caught.exception.__cause__))
                transaction = Path(
                    str(caught.exception).split("backups kept at ", 1)[1]
                )
                self.addCleanup(shutil.rmtree, transaction, ignore_errors=True)
                self.assertTrue(transaction.is_dir())

    def test_a_rollback_failure_keeps_the_transaction_backups(self) -> None:
        config = self.config()
        project = self.project(config)
        skills_root = project / ".github" / "skills"
        real_remove = pack._remove_render_tree

        def interrupt_after_partial_mirror(project_root: Path) -> list[str]:
            partial = (
                project_root / ".agents" / "skills" / "partial" / "SKILL.md"
            )
            partial.parent.mkdir(parents=True, exist_ok=True)
            partial.write_text("# Partial mirror\n", encoding="utf-8")
            raise KeyboardInterrupt

        def refuse_canonical_restore(path: Path) -> None:
            if path == skills_root:
                raise OSError("injected rollback failure")
            real_remove(path)

        with (
            mock.patch.object(
                pack, "run_mirror", interrupt_after_partial_mirror
            ),
            mock.patch.object(
                pack, "_remove_render_tree", refuse_canonical_restore
            ),
            self.assertRaisesRegex(
                pack.PackError, "render rollback failed; backups kept at "
            ) as caught,
        ):
            pack.render(project, pack.load_config(config))

        transaction = Path(
            str(caught.exception).split("backups kept at ", 1)[1]
        )
        self.addCleanup(shutil.rmtree, transaction, ignore_errors=True)
        self.assertTrue((transaction / "prior-skills").is_dir())
        self.assertTrue((transaction / "prior-mirror").is_dir())

    @staticmethod
    def _tree_state(project: Path) -> dict[str, tuple[str, bytes | str]]:
        state: dict[str, tuple[str, bytes | str]] = {}
        for parent in (project / ".github" / "skills", project / ".agents" / "skills"):
            if not parent.exists():
                continue
            for path in sorted(parent.rglob("*")):
                relative = path.relative_to(project).as_posix()
                if path.is_symlink():
                    state[relative] = ("link", os.readlink(path))
                elif path.is_dir():
                    state[relative] = ("dir", "")
                else:
                    state[relative] = ("file", path.read_bytes())
        return state


class ConfigRefusalRenderTests(PackCase):
    """Daemon-parity refusals must happen before a render writes anything."""

    def parser_modes(self) -> list[tuple[str, object]]:
        modes: list[tuple[str, object]] = [("fallback", None)]
        if pack._pyyaml is not None:
            modes.insert(0, ("pyyaml", pack._pyyaml))
        return modes

    def copied_config(self, label: str, *, asma: bool = False) -> Path:
        config = self.tmp / label / "config"
        shutil.copytree(EXAMPLES, config)
        if asma:
            shutil.copy(
                ASMA_FIXTURE, config / "orchestration" / "orchestration.yml"
            )
            tracker = config / "tracker" / "jira.yml"
            tracker.write_text(
                tracker.read_text(encoding="utf-8").replace(
                    "project_key: EXM", "project_key: ASMA"
                ),
                encoding="utf-8",
            )
        return config

    def seeded_project(self, label: str) -> Path:
        project = self.tmp / label / "project"
        for mirror in (".github", ".agents"):
            keep = project / mirror / "skills" / "keep" / "SKILL.md"
            keep.parent.mkdir(parents=True, exist_ok=True)
            keep.write_text("# Keep unchanged\n", encoding="utf-8")
        return project

    def run_main(
        self, config: Path, project: Path, parser: object
    ) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with (
            mock.patch.object(pack, "_pyyaml", parser),
            contextlib.redirect_stdout(stdout),
            contextlib.redirect_stderr(stderr),
        ):
            code = pack.main(
                ["--config-dir", str(config), "render", str(project)]
            )
        return code, stdout.getvalue(), stderr.getvalue()

    @staticmethod
    def tree_state(project: Path) -> dict[str, tuple[str, bytes | str]]:
        return RenderTests._tree_state(project)

    def assert_refuses_without_writes(
        self, config: Path, project: Path, parser: object, message: str
    ) -> None:
        before = self.tree_state(project)
        code, _, stderr = self.run_main(config, project, parser)
        self.assertNotEqual(code, 0)
        self.assertIn(message, stderr)
        self.assertEqual(self.tree_state(project), before)
        written = set(pack._skills(project / ".github" / "skills"))
        self.assertFalse(written & set(pack._skills(pack.PACK_SKILLS)))

    def test_six_invalid_folders_refuse_before_render_under_both_parsers(self) -> None:
        def legacy_json(config: Path, _: Path) -> None:
            (config / "orchestration" / "workstreams.json").write_text(
                "{}\n", encoding="utf-8"
            )

        def embedded_key(config: Path, _: Path) -> None:
            path = config / "orchestration" / "orchestration.yml"
            path.write_text(
                path.read_text(encoding="utf-8").replace(
                    "    project_key: EXM", "    project_key: WRONG"
                ),
                encoding="utf-8",
            )

        def spec_key(config: Path, _: Path) -> None:
            path = config / "tracker" / "jira.yml"
            path.write_text(
                path.read_text(encoding="utf-8").replace(
                    "project_key: EXM", "project_key: WRONG"
                ),
                encoding="utf-8",
            )

        def schema(config: Path, _: Path) -> None:
            path = config / "orchestration" / "orchestration.yml"
            path.write_text(
                path.read_text(encoding="utf-8").replace(
                    "schema_version: 1", "schema_version: 7", 1
                ),
                encoding="utf-8",
            )

        def missing_desk(config: Path, _: Path) -> None:
            (config / "orchestration" / "pr-desk.yml").unlink()

        def escaping_desk(config: Path, outside: Path) -> None:
            outside.write_text("outside: [unreadable\n", encoding="utf-8")
            desk = config / "orchestration" / "pr-desk.yml"
            desk.unlink()
            desk.symlink_to(outside)

        cases = [
            ("legacy-json", legacy_json, "legacy JSON authoring source"),
            ("embedded-key", embedded_key, "invalid project identity"),
            ("spec-key", spec_key, "tracker project_key must equal project.key"),
            ("schema", schema, "unsupported orchestration schema_version"),
            ("missing-desk", missing_desk, "config file reference does not exist"),
            ("escaping-desk", escaping_desk, "escapes the folder"),
        ]
        for parser_name, parser in self.parser_modes():
            for case_name, mutate, message in cases:
                with self.subTest(parser=parser_name, case=case_name):
                    label = f"{parser_name}-{case_name}"
                    config = self.copied_config(label)
                    project = self.seeded_project(label)
                    mutate(config, self.tmp / label / "outside.yml")
                    self.assert_refuses_without_writes(
                        config, project, parser, message
                    )

    def test_malformed_yaml_refuses_before_render_under_both_parsers(self) -> None:
        for parser_name, parser in self.parser_modes():
            with self.subTest(parser=parser_name):
                label = f"{parser_name}-malformed"
                config = self.copied_config(label)
                project = self.seeded_project(label)
                orchestration = config / "orchestration" / "orchestration.yml"
                orchestration.write_text(
                    orchestration.read_text(encoding="utf-8")
                    + "malformed: [\n",
                    encoding="utf-8",
                )
                self.assert_refuses_without_writes(
                    config, project, parser, "orchestration/orchestration.yml"
                )

    def test_reference_containment_accepts_inside_only(self) -> None:
        config = self.copied_config("containment")
        inside = config / "orchestration" / "inside.yml"
        inside.symlink_to(config / "tracker" / "jira.yml")
        self.assertEqual(
            pack._is_relative_inside(config, "orchestration/inside.yml"),
            (config / "tracker" / "jira.yml").resolve(),
        )

        outside = self.tmp / "outside.yml"
        outside.write_text("schema_version: 1\n", encoding="utf-8")
        escaping = config / "orchestration" / "outside.yml"
        escaping.symlink_to(outside)
        with self.assertRaisesRegex(pack.PackError, "escapes the folder"):
            pack._is_relative_inside(config, "orchestration/outside.yml")
        with self.assertRaisesRegex(pack.PackError, "escapes the folder"):
            pack._is_relative_inside(
                config, "orchestration/../tracker/jira.yml"
            )
        with self.assertRaisesRegex(
            pack.PackError, "config authoring source must be YAML"
        ):
            pack._is_relative_inside(config, "tracker/jira.txt")
        for noncanonical in (
            "tracker/./jira.yml",
            "tracker//jira.yml",
            "tracker/jira.yml/",
        ):
            with self.subTest(reference=noncanonical), self.assertRaisesRegex(
                pack.PackError, "escapes the folder"
            ):
                pack._is_relative_inside(config, noncanonical)

    def test_direct_load_refuses_a_missing_tracker_spec(self) -> None:
        config = self.copied_config("missing-tracker-spec")
        catalog = config / "tracker" / "jira.yml"
        catalog.write_text(
            catalog.read_text(encoding="utf-8").replace(
                "  - {kind: external_workflow, "
                "path: tracker/external-workflow.yml}\n",
                "  - {kind: external_workflow, "
                "path: tracker/external-workflow.yml}\n"
                "  - {kind: ticket_fields, path: tracker/missing.yml}\n",
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            pack.PackError, "config file reference does not exist: tracker/missing.yml"
        ):
            pack.load_config(config)

    def test_direct_load_refuses_an_escaping_tracker_spec(self) -> None:
        config = self.copied_config("escaping-tracker-spec")
        catalog = config / "tracker" / "jira.yml"
        catalog.write_text(
            catalog.read_text(encoding="utf-8").replace(
                "path: tracker/external-workflow.yml",
                "path: ../outside.yml",
            ),
            encoding="utf-8",
        )
        outside = config.parent / "outside.yml"
        outside.write_text("schema_version: 1\n", encoding="utf-8")
        with self.assertRaisesRegex(pack.PackError, "escapes the folder"):
            pack.load_config(config)

    def test_direct_load_refuses_a_missing_team_pack_reference(self) -> None:
        config = self.copied_config("missing-team-pack-reference")
        manifest = config / "packs" / "team.yml"
        manifest.write_text(
            manifest.read_text(encoding="utf-8").replace(
                'profile_pack: "packs/profiles.yml"',
                'profile_pack: "packs/missing.yml"',
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            pack.PackError, "config file reference does not exist: packs/missing.yml"
        ):
            pack.load_config(config)

    def test_direct_load_refuses_a_boolean_schema_version(self) -> None:
        config = self.copied_config("boolean-schema-version")
        orchestration = config / "orchestration" / "orchestration.yml"
        orchestration.write_text(
            orchestration.read_text(encoding="utf-8").replace(
                "schema_version: 1", "schema_version: true", 1
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            pack.PackError, "unsupported orchestration schema_version"
        ):
            pack.load_config(config)

    def test_optional_nested_schema_keys_are_checked_only_when_present(self) -> None:
        config = self.copied_config("optional-nested")
        pack.load_config(config)
        orchestration = config / "orchestration" / "orchestration.yml"
        original = orchestration.read_text(encoding="utf-8")
        marker = "  owner: Platform Owner\n"
        self.assertIn(marker, original)
        for key, value in [("commit_message", "null"), ("work_prompt", "[not, mapping]")]:
            orchestration.write_text(
                original.replace(marker, marker + f"  {key}: {value}\n"),
                encoding="utf-8",
            )
            with self.subTest(key=key), self.assertRaisesRegex(
                pack.PackError, rf"project\.{key} must be a mapping"
            ):
                pack.load_config(config)
        orchestration.write_text(
            original.replace(
                marker,
                marker + "  commit_message: {}\n  work_prompt: {}\n",
            ),
            encoding="utf-8",
        )
        pack.load_config(config)
        schema = config / "orchestration" / "orchestration.schema.yml"
        schema.write_text(
            schema.read_text(encoding="utf-8").replace(
                "    commit_message:\n      required: []",
                "    commit_message:\n      required: [prompt_file]",
            ),
            encoding="utf-8",
        )
        orchestration.write_text(
            original.replace(marker, marker + "  commit_message: {}\n"),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            pack.PackError, r"project\.commit_message is missing prompt_file"
        ):
            pack.load_config(config)

    def test_direct_load_refuses_a_missing_pr_desk_settings_reference(self) -> None:
        config = self.copied_config("missing-pr-desk-settings")
        orchestration = config / "orchestration" / "orchestration.yml"
        orchestration.write_text(
            orchestration.read_text(encoding="utf-8").replace(
                "settings: orchestration/pr-desk.yml",
                "settings: orchestration/missing-pr-desk.yml",
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            pack.PackError,
            "config file reference does not exist: "
            "orchestration/missing-pr-desk.yml",
        ):
            pack.load_config(config)

    def test_direct_load_refuses_a_null_declared_reference(self) -> None:
        config = self.copied_config("null-supervision-reference")
        orchestration = config / "orchestration" / "orchestration.yml"
        orchestration.write_text(
            orchestration.read_text(encoding="utf-8").replace(
                "supervision: orchestration/tpm-supervision.yml",
                "supervision: null",
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            pack.PackError, "project.supervision must name a config file"
        ):
            pack.load_config(config)

    def test_render_revalidates_the_selected_folder_before_swapping(self) -> None:
        config = self.copied_config("render-revalidation")
        selected = pack.load_config(config)
        project = self.seeded_project("render-revalidation")
        before = self.tree_state(project)
        (config / "orchestration" / "workstreams.json").write_text(
            "{}\n", encoding="utf-8"
        )

        with self.assertRaisesRegex(
            pack.PackError, "legacy JSON authoring source"
        ):
            pack.render(project, selected)
        self.assertEqual(self.tree_state(project), before)

    def test_project_identity_rules_refuse_under_both_parsers(self) -> None:
        cases = [
            (
                "lowercase-key",
                "  key: EXM\n",
                "  key: exm\n",
            ),
            (
                "numeric-leading-key",
                "  key: EXM\n",
                "  key: 1EX\n",
            ),
            (
                "empty-name",
                "  name: Example Project\n",
                "  name: '   '\n",
            ),
            (
                "empty-check-runs",
                "  check_runs: [publication-branch-title]\n",
                "  check_runs: []\n",
            ),
            (
                "blank-check-run",
                "  check_runs: [publication-branch-title]\n",
                "  check_runs: ['']\n",
            ),
        ]
        for parser_name, parser in self.parser_modes():
            for case_name, old, new in cases:
                with self.subTest(parser=parser_name, case=case_name):
                    label = f"{parser_name}-identity-{case_name}"
                    config = self.copied_config(label)
                    orchestration = config / "orchestration" / "orchestration.yml"
                    orchestration.write_text(
                        orchestration.read_text(encoding="utf-8").replace(
                            old, new
                        ),
                        encoding="utf-8",
                    )
                    if case_name in {"lowercase-key", "numeric-leading-key"}:
                        replacement_key = (
                            "exm" if case_name == "lowercase-key" else "1EX"
                        )
                        orchestration.write_text(
                            orchestration.read_text(encoding="utf-8").replace(
                                "    project_key: EXM\n",
                                f"    project_key: {replacement_key}\n",
                            ),
                            encoding="utf-8",
                        )
                        tracker = config / "tracker" / "jira.yml"
                        tracker.write_text(
                            tracker.read_text(encoding="utf-8").replace(
                                "project_key: EXM",
                                f"project_key: {replacement_key}",
                            ),
                            encoding="utf-8",
                        )
                    project = self.seeded_project(label)
                    self.assert_refuses_without_writes(
                        config,
                        project,
                        parser,
                        "invalid project identity in orchestration.yml",
                    )

    def test_asma_shape_renders_all_skills_and_byte_exact_decisions(self) -> None:
        for parser_name, parser in self.parser_modes():
            with self.subTest(parser=parser_name):
                label = f"{parser_name}-asma"
                config = self.copied_config(label, asma=True)
                project = self.tmp / label / "project"
                project.mkdir()
                code, stdout, stderr = self.run_main(config, project, parser)
                self.assertEqual(code, 0, stderr)
                self.assertIn(f"rendered {len(pack._skills(pack.PACK_SKILLS))} skills", stdout)
                canonical = project / ".github" / "skills"
                mirror = project / ".agents" / "skills"
                self.assertEqual(set(pack._skills(canonical)), set(pack._skills(pack.PACK_SKILLS)))
                decisions = {
                    Path(".pack/_docs/decisions") / path.name: path.read_bytes()
                    for path in (REPO_ROOT / "_docs" / "decisions").glob("*.md")
                }
                # Verify the shared fleet modules by name and content in both trees.
                fleet = Path("epic-orchestration/scripts/kontor_fleet")
                fleet_files = {
                    fleet / name: (REPO_ROOT / "workflow/skills" / fleet / name).read_bytes()
                    for name in (
                        "__init__.py", "__main__.py", "apply.py", "confirmation.py",
                        "continuation.py", "defaults.py", "delegation.py", "team.py",
                        "edit.py",
                        "project_checkpoint.py", "tpm_supervision.py",
                        "direct.py", "dispatch.py", "follow.py", "foreground.py", "guidance.py", "legacy.py", "project.py",
                        "notice.py", "release.py",
                        "quality.py", "replica.py", "reply.py", "review.py", "supervision.py", "tracking.py", "watcher.py",
                        "plan_graph.py", "plan_graph_scope.py", "verified_qa.py",
                        "delivery.py", "lifecycle.py", "preflight.py", "reconciliation.py", "recovery_events.py",
                        "standalone.py", "architect.py", "archive_check.py",
                        "lead_goal.py", "prior_writer.py", "publication.py", "worker_resume.py",
                        "review_witness.py",
                    )
                }
                additions = {
                    Path(name): (REPO_ROOT / "workflow/skills" / name).read_bytes()
                    for name in ("pr-review/scripts/review_evidence.py",
                                 "pr-review/scripts/draft_recovery.py", "kontor-product-ux/SKILL.md")
                }
                expected_files = 51 + len(decisions) + len(fleet_files) + len(additions)
                self.assertIn(
                    Path(".pack/_docs/decisions/2026-12-16-21-31-decision-delegation-and-governance.md"),
                    decisions,
                )
                self.assertEqual(
                    sum(path.is_file() for path in project.rglob("*")), 2 * expected_files
                )
                canonical_files = {
                    path.relative_to(canonical): path.read_bytes()
                    for path in canonical.rglob("*")
                    if path.is_file()
                }
                mirror_files = {
                    path.relative_to(mirror): path.read_bytes()
                    for path in mirror.rglob("*")
                    if path.is_file()
                }
                self.assertEqual(len(canonical_files), expected_files)
                for relative, expected in (decisions | fleet_files | additions).items():
                    with self.subTest(resource=str(relative)):
                        self.assertEqual(canonical_files[relative], expected)
                for name in PUBLIC_DOCS:
                    self.assertEqual(
                        canonical_files[Path(".pack/_docs") / name],
                        (REPO_ROOT / "_docs" / name).read_bytes(),
                    )
                self.assertEqual(mirror_files, canonical_files)

                template = (
                    REPO_ROOT / "workflow" / "templates" / "AGENTS.md"
                ).read_text(encoding="utf-8")
                selected = pack.load_config(config)
                agents = pack._render_text(
                    template, selected.project, "workflow/templates/AGENTS.md"
                )
                self.assertIn("| Holidays | NO |", agents)
                constitution = Path(".pack/_docs/PRINCIPLES.md")
                self.assertIn(f".agents/skills/{constitution}", agents)
                self.assertIn(b"## Constitution\n", mirror_files[constitution])
                self.assertNotIn("| Holidays | false |", agents)

    def test_neutral_project_bindings_match_under_both_parsers(self) -> None:
        for parser_name, parser in self.parser_modes():
            with self.subTest(parser=parser_name), mock.patch.object(
                pack, "_pyyaml", parser
            ):
                entry = pack.load_yaml(EXAMPLES / "orchestration/orchestration.yml")
                project = entry["project"]
                team = pack.load_yaml(EXAMPLES / entry["core_team"])
                app = pack.load_yaml(EXAMPLES / "forge/github-app.example.yml")
                self.assertRegex(team["role_catalog"]["content_hash"], r"^[0-9a-f]{64}$")
                self.assertEqual(app["project_id"], project["project_id"])
                self.assertEqual(app["repositories"], project["forge"]["repositories"])

    def test_neutral_holiday_country_is_a_string_under_both_parsers(self) -> None:
        source = EXAMPLES / "orchestration" / "orchestration.yml"
        for parser_name, parser in self.parser_modes():
            with self.subTest(parser=parser_name), mock.patch.object(
                pack, "_pyyaml", parser
            ):
                document = pack.load_yaml(source)
                countries = document["project"]["holiday_countries"]
                self.assertEqual(countries, ["NO"])
                self.assertIs(type(countries[0]), str)


class ConfigSelectionTests(PackCase):
    def test_an_absent_selection_is_refused_by_name(self) -> None:
        caller = self.tmp / "caller"
        shutil.copytree(EXAMPLES, caller)
        (caller / "project" / "_docs").mkdir(parents=True)
        result = self.run_pack("check", "project", cwd=caller)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--config-dir", result.stderr)
        self.assertIn("KONTOR_CONFIG_DIR", result.stderr)

    def test_a_missing_folder_is_refused_by_name(self) -> None:
        result = self.run_pack(
            "--config-dir", str(self.tmp / "missing"), "check", str(self.tmp)
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not exist", result.stderr)

    def test_the_flag_wins_over_the_environment(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir",
            str(config),
            "render",
            str(project),
            env=clean_env(
                KONTOR_CONFIG_DIR=str(self.tmp / "does-not-exist")
            ),
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_resolution_does_not_depend_on_the_caller_directory(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        project.mkdir()
        first = self.run_pack(
            "--config-dir",
            "config",
            "render",
            "project",
            cwd=self.tmp,
            env=clean_env(KONTOR_CONFIG_DIR=str(self.tmp)),
        )
        self.assertEqual(first.returncode, 0, first.stderr)
        from_here = self.run_pack(
            "--config-dir",
            str(config),
            "render",
            str(project),
            cwd=REPO_ROOT,
        )
        self.assertEqual(from_here.returncode, 0, from_here.stderr)
        self.assertIn(str(config.resolve()), from_here.stdout)


class CheckTests(PackCase):
    def test_check_passes_on_an_empty_project(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        (project / "_docs").mkdir(parents=True)
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_check_passes_on_a_rendered_project(self) -> None:
        config = self.config()
        project = self.project(config)
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_schema_project_required_drives_missing_keys(self) -> None:
        config = self.config()
        schema = config / "orchestration" / "orchestration.schema.yml"
        text = schema.read_text(encoding="utf-8")
        schema.write_text(
            text.replace(
                "project:\n  required:\n    - key\n",
                "project:\n  required:\n    - custom_required\n    - key\n",
            ),
            encoding="utf-8",
        )
        project = self.tmp / "project"
        (project / "_docs").mkdir(parents=True)
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("custom_required", result.stderr)

    def test_a_missing_parameter_fails_check(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace("  owner: Platform Owner\n", ""), encoding="utf-8"
        )
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("owner", result.stderr)

    def test_a_link_to_an_explicit_html_anchor_passes(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(
            project,
            "_docs/guide.md",
            '# Guide\n\n<a id="manual-anchor"></a>\n',
        )
        self.write_doc(
            project,
            "_docs/other.md",
            "# Other\n\n[guide](guide.md#manual-anchor)\n",
        )
        self.router(
            project,
            [("Guide", "guide.md"), ("Other", "other.md")],
        )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_broken_anchor_fails_check(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(
            project,
            "_docs/guide.md",
            "# Guide\n\nSee [workflow](WORKFLOW.md#not-a-heading).\n",
        )
        self.router(project, [("Guide", "guide.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("broken anchor", result.stderr)
        self.assertIn("guide.md", result.stderr)

    def test_an_unrouted_document_fails_check(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(project, "_docs/extra.md", "# Extra\n")
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("unrouted document", result.stderr)
        self.assertIn("extra.md", result.stderr)

    def test_rendered_skill_same_file_anchor_is_checked(self) -> None:
        config = self.config()
        project = self.project(config)
        for base in (".github", ".agents"):
            path = project / base / "skills" / "epic-orchestration" / "SKILL.md"
            path.write_text(
                path.read_text(encoding="utf-8")
                + "\n[missing heading](#nonexistent-heading)\n",
                encoding="utf-8",
            )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("broken anchor", result.stderr)
        self.assertIn("#nonexistent-heading", result.stderr)

    def test_rendered_skill_links_are_checked(self) -> None:
        config = self.config()
        project = self.project(config)
        for base in (".github", ".agents"):
            path = project / base / "skills" / "epic-orchestration" / "SKILL.md"
            path.write_text(
                path.read_text(encoding="utf-8")
                + "\n[missing](missing.md)\n",
                encoding="utf-8",
            )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("broken link", result.stderr)
        self.assertIn("missing.md", result.stderr)

    def test_an_invalid_documentation_path_does_not_disable_checks(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace(
                "  documentation_roots: [project/_docs]",
                "  documentation_roots: [project/_docs, ../outside]",
            ),
            encoding="utf-8",
        )
        project = self.project(config)
        self.write_doc(project, "_docs/extra.md", "# Extra\n")
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("escapes the project", result.stderr)
        self.assertIn("unrouted document", result.stderr)
        self.assertIn("extra.md", result.stderr)

    def test_an_undeclared_resource_root_is_refused(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace(
                "  documentation_roots: [project/_docs]",
                "  documentation_roots: [unknown/_docs]",
            ),
            encoding="utf-8",
        )
        project = self.project(config)
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("undeclared resource root", result.stderr)

    def test_a_resource_root_must_be_listed_in_forge_repositories(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        orchestration.write_text(
            text.replace(
                "    project: example-org/example-project\n",
                "    project: example-org/unlisted\n",
            ),
            encoding="utf-8",
        )
        project = self.project(config)
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            "does not name a project.forge.repositories entry",
            result.stderr,
        )

    def test_a_missing_documentation_root_is_refused(self) -> None:
        config = self.config()
        project = self.tmp / "project"
        project.mkdir()
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            "documentation_roots path does not exist: project/_docs",
            result.stderr,
        )

    def test_yaml_boolean_always_apply_is_enforced(self) -> None:
        config = self.config()
        project = self.project(config)
        rule = project / ".github" / "rules" / "wide.mdc"
        rule.parent.mkdir(parents=True, exist_ok=True)
        rule.write_text(
            "---\n"
            "description: wide rule\n"
            "globs: '**'\n"
            "alwaysApply: true\n"
            "---\n"
            + ("x" * 17000)
            + "\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("Cursor unconditional instructions", result.stderr)

    def test_nested_routers_are_allowed(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(project, "_docs/sub/guide.md", "# Guide\n")
        self.write_doc(
            project,
            "_docs/sub/index.md",
            "# Sub documentation index\n\n"
            "| Document | Summary | Status | When to load |\n"
            "| --- | --- | --- | --- |\n"
            "| [Guide](guide.md) | Guide | Current | Always |\n",
        )
        self.router(project, [("Sub index", "sub/index.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_nested_router_must_route_its_documents(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(project, "_docs/sub/guide.md", "# Guide\n")
        self.write_doc(
            project,
            "_docs/sub/index.md",
            "# Sub documentation index\n\n"
            "| Document | Summary | Status | When to load |\n"
            "| --- | --- | --- | --- |\n"
            "| [Other](other.md) | Other | Current | Always |\n",
        )
        self.write_doc(project, "_docs/sub/other.md", "# Other\n")
        self.router(project, [("Sub index", "sub/index.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("unrouted document", result.stderr)
        self.assertIn("guide.md", result.stderr)

    def test_a_json_escaped_home_path_fails_public_lint(self) -> None:
        config = self.config()
        project = self.project(config)
        escaped = "\\" + "/" + "Users" + "\\" + "/" + "jdoe"
        self.write_doc(
            project,
            "_docs/notes.md",
            '# Notes\n\n{"path": "' + escaped + '"}\n',
        )
        self.router(project, [("Notes", "notes.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("home_path", result.stderr)

    def test_a_synthetic_evidence_receipt_is_refused(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(
            project,
            "_docs/evidence/EXM-1/receipts/run.md",
            "# Run receipt\n\nresult: synthetic\n",
        )
        self.router(
            project,
            [("Evidence receipt", "evidence/EXM-1/receipts/run.md")],
        )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("run_receipt", result.stderr)
        self.assertIn(
            "project/_docs/evidence/EXM-1/receipts/run.md",
            result.stderr,
        )

    def test_explicit_resource_roots_keep_repositories_separate(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        text = text.replace(
            "    project: example-org/example-project\n",
            "    one: example-org/one\n    two: example-org/two\n",
        )
        text = text.replace(
            "      - example-org/example-project\n",
            "      - example-org/one\n      - example-org/two\n",
        )
        text = text.replace(
            "decision_records_root: project/_docs/decisions/",
            "decision_records_root: one/_docs/decisions/",
        )
        text = text.replace(
            "  documentation_roots: [project/_docs]",
            "  documentation_roots: [one/_docs, two/_docs]",
        )
        text = text.replace(
            "  gap_ledger: project/_docs/GAPS.md",
            "  gap_ledger: one/_docs/GAPS.md",
        )
        text = text.replace(
            "  glossary: project/_docs/GLOSSARY.md",
            "  glossary: one/_docs/GLOSSARY.md",
        )
        orchestration.write_text(text, encoding="utf-8")

        one = self.tmp / "one"
        two = self.tmp / "two"
        candidate = self.tmp / "candidate"
        (one / "_docs").mkdir(parents=True)
        (two / "_docs").mkdir(parents=True)
        candidate.mkdir()
        (two / "_docs" / "index.md").write_text(
            "# Docs\n\n"
            "| Document | Summary | Status | When to load |\n"
            "| --- | --- | --- | --- |\n"
            "| [Guide](guide.md) | Guide | Current | Always |\n",
            encoding="utf-8",
        )
        (two / "_docs" / "guide.md").write_text(
            "# Guide\n\n[missing](missing.md)\n", encoding="utf-8"
        )

        unchecked = self.run_pack(
            "--config-dir", str(config), "check", str(candidate)
        )
        self.assertEqual(unchecked.returncode, 1)
        self.assertIn("cannot be checked without --resource-root", unchecked.stderr)
        self.assertIn("[NOTE] resource root one", unchecked.stdout)
        self.assertIn("[NOTE] resource root two", unchecked.stdout)

        checked = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(candidate),
            "--resource-root",
            f"one={one}",
            "--resource-root",
            f"two={two}",
        )
        self.assertEqual(checked.returncode, 1)
        self.assertIn("two/_docs/guide.md", checked.stderr)
        self.assertIn("broken link", checked.stderr)
        self.assertNotIn("candidate/_docs", checked.stderr)

        (one / "_docs" / "plans").mkdir()
        (one / "_docs" / "plans" / "plan-one.md").write_text(
            "# Plan one\n", encoding="utf-8"
        )
        sibling_plan = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(candidate),
            "--resource-root",
            f"one={one}",
            "--resource-root",
            f"two={two}",
            "--plan-graphs",
            "marker",
            "--no-links",
            "--no-routed-once",
            "--no-public-lint",
        )
        self.assertEqual(sibling_plan.returncode, 0, sibling_plan.stderr)

        strict_plan = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(candidate),
            "--resource-root",
            f"one={one}",
            "--resource-root",
            f"two={two}",
            "--plan-graphs",
            "all",
            "--no-links",
            "--no-routed-once",
            "--no-public-lint",
        )
        self.assertEqual(strict_plan.returncode, 1)
        self.assertIn(
            "one/_docs/plans/plan-one.md: current plan requires",
            strict_plan.stderr,
        )
        self.assertNotIn(str(one), strict_plan.stderr)

        held = one / "_docs" / "plans" / "plan-held.md"
        held.write_text(
            "---\n"
            "status: On Hold\n"
            "orchestration: paseo\n"
            "hold:\n"
            "  reason: waiting_on_dependency\n"
            "  owner: Platform Owner\n"
            "  lifts_when: the dependency closes\n"
            "  review_by: 2020-01-01\n"
            "---\n\n"
            "# Held plan\n",
            encoding="utf-8",
        )
        held_result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(candidate),
            "--resource-root",
            f"one={one}",
            "--resource-root",
            f"two={two}",
            "--plan-graphs",
            "marker",
            "--no-links",
            "--no-routed-once",
            "--no-public-lint",
        )
        self.assertEqual(held_result.returncode, 1)
        self.assertIn(
            "one/_docs/plans/plan-held.md: expired hold",
            held_result.stderr,
        )
        self.assertNotIn(str(one), held_result.stderr)

        (two / "_docs" / "README.md").write_text(
            "# Second documentation index\n", encoding="utf-8"
        )
        ambiguous_routers = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(candidate),
            "--resource-root",
            f"one={one}",
            "--resource-root",
            f"two={two}",
            "--plan-graphs",
            "marker",
            "--no-links",
            "--no-public-lint",
        )
        self.assertEqual(ambiguous_routers.returncode, 1)
        self.assertIn(
            "more than one documentation router in two/_docs",
            ambiguous_routers.stderr,
        )
        self.assertNotIn(str(two), ambiguous_routers.stderr)

    def test_an_undeclared_resource_override_is_refused(self) -> None:
        config = self.config()
        project = self.project(config)
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--resource-root",
            f"other={project}",
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("undeclared resource root override", result.stderr)

    def test_non_pack_skill_placeholders_are_ignored(self) -> None:
        config = self.config()
        project = self.project(config)
        text = (
            "---\n"
            "name: asma-only\n"
            "description: A project-owned skill with its own template syntax.\n"
            "---\n\n"
            "# Project skill\n\n{{ project-owned-value }}\n"
        )
        for base in (".github", ".agents"):
            directory = project / base / "skills" / "asma-only"
            directory.mkdir(parents=True)
            (directory / "SKILL.md").write_text(text, encoding="utf-8")
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_rendered_link_that_leaves_the_skill_tree_is_refused(self) -> None:
        config = self.config()
        project = self.project(config)
        for base in (".github", ".agents"):
            path = project / base / "skills" / "epic-orchestration" / "SKILL.md"
            path.write_text(
                path.read_text(encoding="utf-8")
                + "\n[outside](../../../_docs/WORKFLOW.md)\n",
                encoding="utf-8",
            )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("relative link leaves the skill tree", result.stderr)

    def test_missing_rendered_resource_mirror_is_refused(self) -> None:
        config = self.config()
        project = self.project(config)
        shutil.rmtree(project / ".agents" / "skills" / ".pack")
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("missing .agents mirror", result.stderr)

    def test_rendered_resource_mirror_content_is_checked(self) -> None:
        config = self.config()
        project = self.project(config)
        target = (
            project
            / ".agents"
            / "skills"
            / ".pack"
            / "_docs"
            / "WORKFLOW.md"
        )
        target.write_text("changed\n", encoding="utf-8")
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("differ from the .agents mirror", result.stderr)

    def test_a_rendered_pack_placeholder_is_refused(self) -> None:
        config = self.config()
        project = self.project(config)
        for base in (".github", ".agents"):
            path = project / base / "skills" / "epic-orchestration" / "SKILL.md"
            path.write_text(
                path.read_text(encoding="utf-8")
                + "\n{{ project.owner }}\n",
                encoding="utf-8",
            )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("unfilled placeholder", result.stderr)

    def test_plan_graphs_marker_allows_a_current_plan_without_a_graph(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(
            project,
            "_docs/plans/plan-no-graph.md",
            "---\nstatus: Draft\norchestration: paseo\n---\n\n"
            "# No graph\n\n## 2. Implementation Steps\n\n"
            "| Task | Tracker key | Description | Closure condition | "
            "Completed | Date |\n"
            "| --- | --- | --- | --- | --- | --- |\n"
            "| TASK-001 | EXM-1 | Do | Done | | |\n",
        )
        self.router(project, [("No graph", "plans/plan-no-graph.md")])
        strict = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(strict.returncode, 1)
        self.assertIn("current plan requires", strict.stderr)
        marker = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--plan-graphs",
            "marker",
        )
        self.assertEqual(marker.returncode, 0, marker.stderr)

    def test_plan_graphs_changed_checks_only_changed_plans(self) -> None:
        config = self.config()
        project = self.project(config)
        plan = self.add_plan(
            project,
            config,
            plan=self.plan_text(),
            relative="_docs/plans/plan-changed.md",
        )
        self.router(project, [("Changed plan", "plans/plan-changed.md")])
        subprocess.run(["git", "init"], cwd=project, check=True,
                       capture_output=True)
        subprocess.run(
            ["git", "config", "user.email", "test@example.invalid"],
            cwd=project,
            check=True,
            capture_output=True,
        )
        subprocess.run(
            ["git", "config", "user.name", "Test"],
            cwd=project,
            check=True,
            capture_output=True,
        )
        subprocess.run(["git", "add", "-A"], cwd=project, check=True,
                       capture_output=True)
        subprocess.run(
            ["git", "commit", "-m", "base"],
            cwd=project,
            check=True,
            capture_output=True,
        )
        plan.write_text(
            "---\nstatus: Draft\norchestration: paseo\n---\n\n"
            "# Changed plan\n",
            encoding="utf-8",
        )
        changed = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--plan-graphs",
            "changed",
            "--base",
            "HEAD",
        )
        self.assertEqual(changed.returncode, 1)
        self.assertIn("current plan requires", changed.stderr)
        marker = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--plan-graphs",
            "marker",
        )
        self.assertEqual(marker.returncode, 0, marker.stderr)

    def test_plan_graphs_changed_skips_unchanged_graph_less_plans(self) -> None:
        config = self.config()
        project = self.project(config)
        unchanged = self.tmp / "project" / "_docs" / "plans" / "plan-stable.md"
        changed = self.tmp / "project" / "_docs" / "plans" / "plan-moved.md"
        graph_less = (
            "---\nstatus: Draft\norchestration: paseo\n---\n\n"
            "# Plan\n"
        )
        for path in (unchanged, changed):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(graph_less, encoding="utf-8")
        self.router(
            project,
            [
                ("Stable plan", "plans/plan-stable.md"),
                ("Moved plan", "plans/plan-moved.md"),
            ],
        )
        subprocess.run(["git", "init"], cwd=project, check=True,
                       capture_output=True)
        subprocess.run(
            ["git", "config", "user.email", "test@example.invalid"],
            cwd=project,
            check=True,
            capture_output=True,
        )
        subprocess.run(
            ["git", "config", "user.name", "Test"],
            cwd=project,
            check=True,
            capture_output=True,
        )
        subprocess.run(["git", "add", "-A"], cwd=project, check=True,
                       capture_output=True)
        subprocess.run(
            ["git", "commit", "-m", "base"],
            cwd=project,
            check=True,
            capture_output=True,
        )
        changed.write_text(
            "---\nstatus: Completed\norchestration: paseo\n---\n\n"
            "# Plan\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--plan-graphs",
            "changed",
            "--base",
            "HEAD",
            "--no-links",
            "--no-routed-once",
            "--no-public-lint",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("plan-stable.md", result.stderr)

    def test_plan_graphs_changed_requires_a_base(self) -> None:
        config = self.config()
        project = self.project(config)
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--plan-graphs",
            "changed",
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires --base", result.stderr)

    def test_no_routed_once_and_no_public_lint_are_explicit_opt_outs(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(project, "_docs/extra.md", "# Extra\n")
        escaped = "\\" + "/" + "Users" + "\\" + "/" + "jdoe"
        self.write_doc(
            project,
            "_docs/notes.md",
            '# Notes\n\n[broken](missing.md)\n\n'
            '{"path": "' + escaped + '"}\n',
        )
        self.router(project, [("Notes", "notes.md")])
        refused = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(refused.returncode, 1)
        self.assertIn("unrouted document", refused.stderr)
        self.assertIn("broken link", refused.stderr)
        self.assertIn("home_path", refused.stderr)
        accepted = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--no-routed-once",
            "--no-public-lint",
            "--no-links",
        )
        self.assertEqual(accepted.returncode, 0, accepted.stderr)

    def test_routing_requires_one_claude_import(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(project, "AGENTS.md", "# Agents\n")
        self.write_doc(project, "CLAUDE.md", "# Claude\n")
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("must import AGENTS.md exactly once", result.stderr)

    def test_malformed_frontmatter_without_a_hold_is_ignored(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(
            project,
            "_docs/plans/plan-legacy.md",
            "---\n"
            "> **Date:** 2026-07-13 13:45\n"
            "---\n\n"
            "# Legacy plan\n",
        )
        self.router(project, [("Legacy", "plans/plan-legacy.md")])
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            "--plan-graphs",
            "marker",
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_an_expired_hold_fails_check(self) -> None:
        config = self.config()
        project = self.project(config)
        yesterday = (date.today() - timedelta(days=1)).isoformat()
        hold = (
            "hold:\n"
            "  reason: waiting_on_dependency\n"
            "  owner: Platform Owner\n"
            "  lifts_when: The dependency lands\n"
            f"  review_by: '{yesterday}'"
        )
        self.add_plan(
            project,
            config,
            plan=self.plan_text(status="On Hold", hold=hold),
            relative="_docs/plans/plan-held.md",
        )
        self.router(project, [("Held plan", "plans/plan-held.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("expired hold", result.stderr)

    def test_a_valid_hold_passes_check(self) -> None:
        config = self.config()
        project = self.project(config)
        review = (date.today() + timedelta(days=7)).isoformat()
        hold = (
            "hold:\n"
            "  reason: waiting_on_dependency\n"
            "  owner: Platform Owner\n"
            "  lifts_when: The dependency lands\n"
            f"  review_by: '{review}'"
        )
        self.add_plan(
            project,
            config,
            plan=self.plan_text(status="On Hold", hold=hold),
            relative="_docs/plans/plan-held.md",
        )
        self.router(project, [("Held plan", "plans/plan-held.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_hold_fields_and_review_window_are_checked(self) -> None:
        config = self.config()
        project = self.project(config)
        review = (date.today() + timedelta(days=60)).isoformat()
        hold = (
            "hold:\n"
            "  reason: not_a_reason\n"
            "  owner: ''\n"
            "  lifts_when: ''\n"
            f"  review_by: '{review}'"
        )
        self.add_plan(
            project,
            config,
            plan=self.plan_text(status="On Hold", hold=hold),
            relative="_docs/plans/plan-held.md",
        )
        self.router(project, [("Held plan", "plans/plan-held.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("hold reason", result.stderr)
        self.assertIn("hold field owner", result.stderr)
        self.assertIn("hold field lifts_when", result.stderr)
        self.assertIn("more than 30 days ahead", result.stderr)

    def test_mirror_and_metadata_are_checked(self) -> None:
        config = self.config()
        project = self.project(config)
        mirror = (
            project / ".agents" / "skills" / "epic-orchestration" / "SKILL.md"
        )
        mirror.write_text(
            mirror.read_text(encoding="utf-8") + "\nhand edit\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("mirror differs", result.stderr)

    def test_skill_metadata_is_checked(self) -> None:
        config = self.config()
        project = self.project(config)
        skill = (
            project / ".github" / "skills" / "epic-orchestration" / "SKILL.md"
        )
        text = skill.read_text(encoding="utf-8")
        skill.write_text(
            text.replace(
                "name: epic-orchestration", "name: not-the-directory", 1
            ),
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("differs from directory", result.stderr)

    def test_a_configured_but_missing_validator_fails_clearly(self) -> None:
        config = self.config()
        project = self.project(config)
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            env=clean_env(
                ASMA_PLAN_GRAPH_VALIDATOR=str(self.tmp / "missing-validator.py")
            ),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ASMA_PLAN_GRAPH_VALIDATOR", result.stderr)
        self.assertIn("refusing to skip", result.stderr)

    def test_ci_does_not_require_an_external_validator(self) -> None:
        config = self.config()
        project = self.project(config)
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            env=clean_env(CI="true"),
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_the_plan_graph_uses_the_project_key_pattern(self) -> None:
        config = self.config()
        project = self.project(config)
        plan = self.add_plan(
            project,
            config,
            plan=self.plan_text(),
            relative="_docs/plans/plan-wrong-key.md",
        )
        text = plan.read_text(encoding="utf-8")
        plan.write_text(
            text.replace("EXM-1", "exm-1").replace("EXM-100", "exm-100"),
            encoding="utf-8",
        )
        self.router(project, [("Wrong key", "plans/plan-wrong-key.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("key_pattern", result.stderr)

    def test_the_plan_graph_uses_a_custom_key_pattern(self) -> None:
        config = self.config()
        orchestration = config / "orchestration" / "orchestration.yml"
        text = orchestration.read_text(encoding="utf-8")
        text = text.replace("  key: EXM\n", "  key: KTR\n")
        text = text.replace("    project_key: EXM\n", "    project_key: KTR\n")
        text = text.replace(
            "    key_pattern: '^[A-Z][A-Z0-9]{1,9}-[0-9]+$'",
            "    key_pattern: '^KTR_[0-9]+$'",
        )
        orchestration.write_text(text, encoding="utf-8")
        tracker = config / "tracker" / "jira.yml"
        tracker.write_text(
            tracker.read_text(encoding="utf-8").replace(
                "project_key: EXM", "project_key: KTR"
            ),
            encoding="utf-8",
        )
        project = self.project(config)
        self.add_plan(
            project,
            config,
            plan=self.plan_text(tracker="KTR_1", epic="KTR_100"),
            relative="_docs/plans/plan-custom-key.md",
        )
        self.router(project, [("Custom key", "plans/plan-custom-key.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_the_external_validator_is_invoked(self) -> None:
        config = self.config()
        project = self.project(config)
        self.add_plan(
            project,
            config,
            plan=self.plan_text(),
            relative="_docs/plans/plan-example.md",
        )
        self.router(project, [("Example plan", "plans/plan-example.md")])
        marker = self.tmp / "validator-ran.txt"
        validator = self.tmp / "validator.py"
        validator.write_text(
            "from pathlib import Path\n"
            f"Path({str(marker)!r}).write_text('ran', encoding='utf-8')\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            env=clean_env(KONTOR_PLAN_GRAPH_VALIDATOR=str(validator)),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(marker.is_file())

    def test_an_external_validator_is_run_when_configured(self) -> None:
        config = self.config()
        project = self.project(config)
        self.add_plan(
            project,
            config,
            plan=self.plan_text(),
            relative="_docs/plans/plan-example.md",
        )
        self.router(project, [("Example plan", "plans/plan-example.md")])
        marker = self.tmp / "asma-validator-args.txt"
        validator = self.tmp / "asma-validator.py"
        validator.write_text(
            "import sys\n"
            "from pathlib import Path\n"
            f"Path({str(marker)!r}).write_text('\\n'.join(sys.argv[1:]), encoding='utf-8')\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            env=clean_env(ASMA_PLAN_GRAPH_VALIDATOR=str(validator)),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        arguments = marker.read_text(encoding="utf-8").splitlines()
        self.assertEqual(arguments[:3], ["--project-key", "EXM", "validate"])
        self.assertTrue(arguments[-1].endswith("plan-example.md"), arguments)

    def test_a_neutral_validator_name_is_supported(self) -> None:
        config = self.config()
        project = self.project(config)
        self.add_plan(
            project,
            config,
            plan=self.plan_text(),
            relative="_docs/plans/plan-example.md",
        )
        self.router(project, [("Example plan", "plans/plan-example.md")])
        marker = self.tmp / "neutral-validator-ran.txt"
        validator = self.tmp / "neutral-validator.py"
        validator.write_text(
            "from pathlib import Path\n"
            f"Path({str(marker)!r}).write_text('ran', encoding='utf-8')\n",
            encoding="utf-8",
        )
        result = self.run_pack(
            "--config-dir",
            str(config),
            "check",
            str(project),
            env=clean_env(KONTOR_PLAN_GRAPH_VALIDATOR=str(validator)),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(marker.is_file())

    def test_the_plan_graph_is_mandatory_for_a_current_plan(self) -> None:
        config = self.config()
        project = self.project(config)
        self.write_doc(
            project,
            "_docs/plans/plan-no-graph.md",
            "---\nstatus: Draft\norchestration: paseo\n---\n\n"
            "# No graph\n\n## 2. Implementation Steps\n\n"
            "| Task | Tracker key | Description | Closure condition | "
            "Completed | Date |\n"
            "| --- | --- | --- | --- | --- | --- |\n"
            "| TASK-001 | EXM-1 | Do | Done | | |\n",
        )
        self.router(project, [("No graph", "plans/plan-no-graph.md")])
        result = self.run_pack(
            "--config-dir", str(config), "check", str(project)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("plan-graph", result.stderr)


class AdapterTests(PackCase):
    def test_install_adapters_requires_an_explicit_target(self) -> None:
        config = self.config()
        project = self.project(config)
        result = self.run_pack("install-adapters", str(project), "--apply")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--target-root", result.stderr)

    def test_install_adapters_links_each_canonical_skill(self) -> None:
        config = self.config()
        project = self.project(config)
        target = self.tmp / "target"
        target.mkdir()
        before = self.run_pack(
            "install-adapters",
            str(project),
            "--target-root",
            str(target),
            "--check",
        )
        self.assertNotEqual(before.returncode, 0)
        applied = self.run_pack(
            "install-adapters",
            str(project),
            "--target-root",
            str(target),
            "--apply",
        )
        self.assertEqual(applied.returncode, 0, applied.stderr)
        source = project / ".github" / "skills" / "epic-orchestration"
        for base in (".agents", ".claude"):
            link = target / base / "skills" / "epic-orchestration"
            self.assertTrue(link.is_symlink())
            self.assertEqual(link.resolve(), source.resolve())
        after = self.run_pack(
            "install-adapters",
            str(project),
            "--target-root",
            str(target),
            "--check",
        )
        self.assertEqual(after.returncode, 0, after.stderr)


if __name__ == "__main__":
    unittest.main()

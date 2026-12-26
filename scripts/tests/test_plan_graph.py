"""Behavior tests for canonical plan graphs and staged-content enforcement."""

import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = (
    ROOT
    / "workflow/skills/epic-orchestration/scripts/kontor_fleet/plan_graph.py"
)
KEY = "DEMO"
SPEC = importlib.util.spec_from_file_location("plan_graph", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
MODULE.configure(KEY)


def graph_fixture() -> dict:
    """A diamond with a long join, bound siblings and an external fence."""
    return {
        "schema_version": 1,
        "epic": {"jira": "DEMO-100", "kontor_id": None},
        "tasks": [
            {
                "id": key,
                "title": f"Outcome {key}",
                "phase": "Phase 1",
                "jira": f"DEMO-{101 + i}",
                "kontor_id": None,
                "depends_on": deps,
            }
            for i, (key, deps) in enumerate(
                [
                    ("T-01", []),
                    ("T-02", ["T-01"]),
                    ("T-03", []),
                    ("T-04", ["T-02", "T-03"]),
                ]
            )
        ],
        "external_fences": [
            {
                "task": "T-03",
                "prerequisite": "DEMO-200",
                "owner": "Release owner",
                "lift_condition": "Candidate recorded",
            }
        ],
    }


def plan_fixture(graph: dict | None = None) -> str:
    """Author a complete structural fixture with the derived view."""
    graph = graph or graph_fixture()
    rows = "\n".join(
        f"| {task['id']} | Deliver outcome | Outcome verified |"
        for task in graph["tasks"]
    )
    text = (
        "---\ngoal: A verifiable outcome\norchestration: paseo\n---\n"
        "# Example\n\n## 2. Implementation Steps\n\n"
        "### Implementation Phase 1\n\n"
        "| Task | Description | Closure condition |\n|---|---|---|\n"
        + rows
        + "\n\n"
        + MODULE.SECTION
        + "\n\n```plan-graph\n"
        + json.dumps(graph, indent=2)
        + "\n```\n\n"
        + MODULE.START
        + "\n"
        + MODULE.END
        + "\n\n#### (c) Scheduling facts\n"
        "Capacity is an owner decision.\n\n## 3. Alternatives\n"
    )
    return MODULE.sync_view(text)


class GraphTests(unittest.TestCase):
    """Reject ambiguous, incomplete or cyclic graphs; derive actual depth."""

    def test_join_uses_longest_path_and_fence_does_not_create_edge(self):
        result = MODULE.export_plan(plan_fixture(), "example.md")
        self.assertEqual([n["wave"] for n in result["nodes"]], [0, 1, 0, 2])
        self.assertEqual(len(result["edges"]), 3)
        self.assertEqual(len(result["external_fences"]), 1)
        self.assertNotIn("ready", json.dumps(result))
        self.assertEqual(
            result, MODULE.export_plan(plan_fixture(), "example.md")
        )

    def test_independent_roots_and_single_task_are_valid(self):
        graph = graph_fixture()
        graph["tasks"] = graph["tasks"][:1]
        graph["external_fences"] = []
        self.assertEqual(MODULE.load_plan(plan_fixture(graph))[1], {"T-01": 0})

    def test_bad_graphs_refuse(self):
        base = graph_fixture()
        cases = []

        def add(name, mutation):
            graph = copy.deepcopy(base)
            mutation(graph)
            cases.append((name, graph))

        add("duplicate ID", lambda g: g["tasks"].append(g["tasks"][0]))
        add("missing task", lambda g: g["tasks"].pop())
        add("unknown", lambda g: g["tasks"][0]["depends_on"].append("T-99"))
        add(
            "external edge",
            lambda g: g["tasks"][0]["depends_on"].append("DEMO-200"),
        )
        add("self", lambda g: g["tasks"][0]["depends_on"].append("T-01"))
        add("cycle", lambda g: g["tasks"][0]["depends_on"].append("T-04"))
        add(
            "duplicate edge",
            lambda g: g["tasks"][1]["depends_on"].append("T-01"),
        )
        add("unknown field", lambda g: g["tasks"][0].update(wave=42))
        add("unknown version", lambda g: g.update(schema_version=2))
        add("boolean version", lambda g: g.update(schema_version=True))
        add("bad type", lambda g: g["tasks"][0].update(depends_on="T-02"))
        add("bad ID", lambda g: g["tasks"][0].update(id="DEMO-900"))
        add("bad title", lambda g: g["tasks"][0].update(title=""))
        add("foreign Jira", lambda g: g["tasks"][0].update(jira="OTHER-12"))
        add("duplicate Jira", lambda g: g["tasks"][0].update(jira="DEMO-100"))
        add("bad fence", lambda g: g["external_fences"][0].update(task="T-99"))
        add(
            "internal fence",
            lambda g: g["external_fences"][0].update(prerequisite="T-01"),
        )
        add("fence owner", lambda g: g["external_fences"][0].update(owner=""))
        add(
            "duplicate fence",
            lambda g: g["external_fences"].append(g["external_fences"][0]),
        )
        for name, graph in cases:
            with self.subTest(name=name), self.assertRaises(MODULE.GraphError):
                MODULE.validate_graph(
                    graph, [t["id"] for t in base["tasks"]], False, False
                )

    def test_duplicate_json_keys_and_non_json_constants_refuse(self):
        text = plan_fixture()
        for replacement in (
            '"schema_version": 1, "schema_version": 1',
            '"schema_version": NaN',
        ):
            with self.subTest(replacement=replacement):
                with self.assertRaises(MODULE.GraphError):
                    MODULE.load_plan(
                        text.replace('"schema_version": 1', replacement)
                    )

    def test_fenced_example_cannot_supply_actual_graph(self):
        text = plan_fixture()
        with self.assertRaisesRegex(MODULE.GraphError, "exactly one"):
            MODULE.load_plan("~~~~markdown\n" + text + "~~~~\n")
        with self.assertRaisesRegex(MODULE.GraphError, "exactly one"):
            MODULE.load_plan(text + "\n```plan-graph\n{}\n```\n")

    def test_bad_placement_and_unclosed_fence(self):
        text = plan_fixture()
        for changed in [
            text.replace(MODULE.SECTION, "### Other"),
            text + "\n```plan-graph\n{}",
            text.replace("```plan-graph", "## 3. Other\n```plan-graph"),
        ]:
            with self.subTest(changed=changed[-40:]):
                with self.assertRaises(MODULE.GraphError):
                    MODULE.load_plan(changed)

    def test_task_table_coverage_and_duplicates(self):
        text = plan_fixture()
        row = "| T-04 | Deliver outcome | Outcome verified |"
        for changed in [
            text.replace(row, ""),
            text.replace(row, row + "\n" + row),
            text.replace("| T-04 |", "| unknown text |"),
        ]:
            with self.assertRaises(MODULE.GraphError):
                MODULE.load_plan(changed)

    def test_missing_or_extra_task_cells_refuse(self):
        """A shifted row cannot pass with Jira in the source-code column."""
        text = plan_fixture()
        row = "| T-04 | Deliver outcome | Outcome verified |"
        for replacement in (
            "| T-04 | Outcome verified |",
            "| T-04 | Legacy code | Deliver outcome | Outcome verified |",
        ):
            with self.subTest(row=replacement):
                with self.assertRaisesRegex(
                    MODULE.GraphError, "T-04: expected 3 cells"
                ):
                    MODULE.load_plan(text.replace(row, replacement))

    def test_empty_closure_refuses(self):
        """Coverage alone does not establish a task's closure condition."""
        text = plan_fixture().replace("Outcome verified", " ", 1)
        with self.assertRaisesRegex(MODULE.GraphError, "Closure condition"):
            MODULE.load_plan(text)

    def test_escaped_pipe_is_content_not_an_extra_column(self):
        """Markdown cell content can contain escaped pipes and code spans."""
        text = plan_fixture().replace(
            "Deliver outcome", r"Check `admin\|editor` alternatives"
        )
        self.assertEqual(len(MODULE.export_plan(text, "example.md")["nodes"]), 4)

    def test_each_phase_table_uses_its_own_column_count(self):
        """Valid phase tables may carry different optional columns."""
        text = plan_fixture().replace(
            "| T-04 | Deliver outcome | Outcome verified |",
            "\n### Implementation Phase 2\n\n"
            "| Task | Description | Closure condition | Date |\n"
            "|---|---|---|---|\n"
            "| T-04 | Deliver outcome | Outcome verified | Pending |",
        )
        self.assertEqual(len(MODULE.export_plan(text, "example.md")["nodes"]), 4)

    def test_derived_drift_and_sync_idempotence(self):
        text = plan_fixture()
        broken = text.replace("wave 2   T-04", "wave 0   T-04")
        with self.assertRaisesRegex(MODULE.GraphError, "stale"):
            MODULE.load_plan(broken)
        self.assertEqual(MODULE.sync_view(broken), text)
        self.assertEqual(MODULE.sync_view(text), text)
        moved = text.replace(MODULE.START, "## 3. Other\n" + MODULE.START)
        with self.assertRaisesRegex(MODULE.GraphError, "inside"):
            MODULE.load_plan(moved)

    def test_draft_null_bindings_and_execution_gate(self):
        graph = graph_fixture()
        graph["tasks"][0]["jira"] = None
        text = plan_fixture(graph)
        MODULE.load_plan(text)
        with self.assertRaisesRegex(MODULE.GraphError, "Jira binding"):
            MODULE.load_plan(text, require_bindings=True)
        governed = plan_fixture().replace(
            "orchestration: paseo", "orchestration: kontor"
        )
        with self.assertRaisesRegex(MODULE.GraphError, "Kontor binding"):
            MODULE.load_plan(governed, require_bindings=True)

    def test_legacy_orchestration_aliases_classify_as_canonical(self):
        # Both spellings: paseo-direct == paseo, kontor-governed ==
        # kontor, including the governed Kontor-binding gate.
        legacy_paseo = plan_fixture().replace(
            "orchestration: paseo", "orchestration: paseo-direct"
        )
        MODULE.load_plan(legacy_paseo)
        legacy_kontor = plan_fixture().replace(
            "orchestration: paseo", "orchestration: kontor-governed"
        )
        MODULE.load_plan(legacy_kontor)
        with self.assertRaisesRegex(MODULE.GraphError, "Kontor binding"):
            MODULE.load_plan(legacy_kontor, require_bindings=True)
        # The milestone scope receipt classifies legacy spellings identically.
        graph = graph_fixture()
        for field, expected in (
            ("paseo", "0 rows outside scope unbound"),
            ("paseo-direct", "0 rows outside scope unbound"),
            ("kontor", "3 rows outside scope unbound"),
            ("kontor-governed", "3 rows outside scope unbound"),
        ):
            canonical = field.split("-", 1)[0]
            scoped_text = milestone_plan(
                graph, governed=canonical == "kontor"
            ).replace(
                f"orchestration: {canonical}", f"orchestration: {field}", 1
            )
            line = MODULE.scoped.pass_line(
                Path("plan.md"), scoped_text, graph, ["T-01"]
            )
            self.assertIn(expected, line, field)

    def test_legacy_asma_structural_fixture_is_valid(self):
        # The older plan template, kept as a structural fixture. The
        # pack's plan template is a placeholder template, not a plan.
        template = ROOT / "_tools/asma-cli/tests/e2e/fixtures/plan-template.md"
        if not template.is_file():
            self.skipTest("legacy fixture is not part of this repository")
        graph, _ = MODULE.load_plan(template.read_text())
        self.assertEqual(len(graph["tasks"]), 6)

    def test_duplicate_orchestration_field_is_ambiguous(self):
        text = plan_fixture().replace(
            "orchestration: paseo",
            "orchestration: paseo\norchestration: other",
        )
        with self.assertRaisesRegex(MODULE.GraphError, "one orchestration"):
            MODULE.load_plan(text)

    def test_plan_without_frontmatter_refuses(self):
        body = plan_fixture().split("---\n", 2)[2]
        with self.assertRaisesRegex(
            MODULE.GraphError, "missing YAML frontmatter"
        ):
            MODULE.load_plan(body)

    def test_plan_detection_ignores_routers_and_skill_examples(self):
        self.assertFalse(MODULE.is_plan("_docs/plans/README.md", "# Index"))
        self.assertFalse(
            MODULE.is_plan(".github/skills/x/plan-template.md", plan_fixture())
        )
        self.assertTrue(MODULE.is_plan("PLAN.md", "# New plan"))
        self.assertTrue(MODULE.is_plan("notes.md", plan_fixture()))


class ProjectKeyTests(unittest.TestCase):
    """The project key is explicit and only that key is accepted."""

    def test_configured_key_binds_jira_keys_message_and_local_task_ids(self):
        MODULE.load_plan(plan_fixture())
        foreign = plan_fixture().replace('"DEMO-', '"OTHER-')
        with self.assertRaisesRegex(
            MODULE.GraphError, "expected confirmed DEMO key or null"
        ):
            MODULE.load_plan(foreign)
        graph = graph_fixture()
        graph["tasks"][0]["id"] = "DEMO-900"
        with self.assertRaisesRegex(MODULE.GraphError, "task.id must be local"):
            MODULE.validate_graph(
                graph, [task["id"] for task in graph["tasks"]], False, False
            )
        other = graph_fixture()
        other["tasks"] = [other["tasks"][0]]
        other["tasks"][0]["id"] = "OTHER-900"
        other["external_fences"] = []
        self.assertEqual(
            len(MODULE.load_plan(plan_fixture(other))[0]["tasks"]), 1
        )

    def test_a_second_key_cannot_overrule_the_first(self):
        with tempfile.TemporaryDirectory() as directory:
            demo = Path(directory) / "demo.md"
            demo.write_text(plan_fixture())
            result = subprocess.run(
                [
                    sys_executable(), str(SCRIPT), "--project-key", "OTHER",
                    "--project-key", "DEMO", "validate", str(demo),
                ],
                text=True, capture_output=True, check=False,
            )
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn("--project-key was given twice", result.stderr)

    def test_other_key_works_and_a_foreign_plan_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            demo = folder / "demo.md"
            demo.write_text(plan_fixture())
            for key, path, code, message in [
                ("DEMO", demo, 0, None),
                ("OTHER", demo, 1, "expected confirmed OTHER key or null"),
            ]:
                result = subprocess.run(
                    [
                        sys_executable(),
                        str(SCRIPT),
                        "--project-key",
                        key,
                        "validate",
                        str(path),
                    ],
                    cwd=directory,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(result.returncode, code, result.stderr)
                if message:
                    self.assertIn(message, result.stderr)
            asma = folder / "asma.md"
            asma.write_text(
                plan_fixture().replace('"DEMO-', '"OTHER-')
            )
            result = subprocess.run(
                [
                    sys_executable(),
                    str(SCRIPT),
                    "--project-key",
                    "DEMO",
                    "validate",
                    str(asma),
                ],
                cwd=directory,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("expected confirmed DEMO key or null", result.stderr)

    def test_missing_or_malformed_key_is_one_clear_line(self):
        with tempfile.TemporaryDirectory() as directory:
            plan = Path(directory) / "plan.md"
            plan.write_text(plan_fixture())
            for arguments, message in [
                (["validate", str(plan)], "--project-key is required"),
                (
                    ["--project-key", "demo", "validate", str(plan)],
                    "--project-key must use upper-case letters and digits",
                ),
                (
                    ["--project-key", "A-1", "validate", str(plan)],
                    "--project-key must use upper-case letters and digits",
                ),
            ]:
                result = subprocess.run(
                    [sys_executable(), str(SCRIPT), *arguments],
                    cwd=directory,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertEqual(len(result.stderr.splitlines()), 1, result.stderr)
                self.assertIn(message, result.stderr)
                self.assertEqual(result.stdout, "")

    def test_script_loads_only_its_scope_sibling(self):
        probe = (
            "import importlib.util, sys\n"
            "from pathlib import Path\n"
            "script = Path(sys.argv[1]).resolve()\n"
            "spec = importlib.util.spec_from_file_location('plan_graph', script)\n"
            "module = importlib.util.module_from_spec(spec)\n"
            "sys.modules['plan_graph'] = module\n"
            "spec.loader.exec_module(module)\n"
            "folder = script.parent\n"
            "loaded = sorted(\n"
            "    name for name, value in list(sys.modules.items())\n"
            "    if getattr(value, '__file__', None)\n"
            "    and Path(value.__file__).resolve().parent == folder\n"
            ")\n"
            "print(','.join(loaded))\n"
        )
        result = subprocess.run(
            [sys_executable(), "-c", probe, str(SCRIPT)],
            cwd=tempfile.gettempdir(),
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            set(result.stdout.strip().split(",")),
            {"plan_graph", "plan_graph_scope"},
            result.stdout,
        )


class GitChecks(unittest.TestCase):
    """The commit gate inspects staged blobs and preserves closed history."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.env = {
            k: v for k, v in os.environ.items() if not k.startswith("GIT_")
        }
        self.env.update(
            GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull
        )
        self.git("init", "-q")
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        self.path = self.root / "_docs/plans/example.md"
        self.path.parent.mkdir(parents=True)
        self.path.write_text(
            "---\ngoal: legacy\n---\n"
            + MODULE.SECTION
            + "\n\nwave 0 T-01\n\n## 3. Alternatives\nOld.\n"
        )
        self.git("add", ".")
        self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", "baseline")

    def git(self, *args):
        return subprocess.run(
            ["git", *args],
            cwd=self.root,
            env=self.env,
            check=True,
            capture_output=True,
        )

    def check(self, *args):
        return subprocess.run(
            [
                sys_executable(),
                str(SCRIPT),
                "--project-key",
                KEY,
                "check-changes",
                *args,
            ],
            cwd=self.root,
            env=self.env,
            capture_output=True,
            text=True,
        )

    def test_active_plan_requires_migration_even_for_receipt_edit(self):
        self.path.write_text(
            self.path.read_text().replace("Old.", "New receipt.")
        )
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 1)
        self.assertIn("plan-graph", result.stderr)

    def test_completed_history_is_retained_but_reactivation_requires_graph(self):
        self.path.write_text(self.path.read_text().replace("goal: legacy", "goal: legacy\nstatus: 'Completed'"))
        self.git("add", ".")
        self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", "completed")
        self.path.write_text(self.path.read_text().replace("Old.", "Receipt."))
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("HISTORICAL", result.stdout)
        self.assertNotIn("PASS", result.stdout)
        self.path.write_text(self.path.read_text().replace("'Completed'", "'In progress'"))
        self.git("add", ".")
        self.assertEqual(self.check("--staged").returncode, 1)

    def test_closed_plan_with_a_graph_is_still_checked(self):
        self.path.write_text(
            self.path.read_text().replace("goal: legacy", "goal: legacy\nstatus: Completed")
            + "\n```plan-graph\n{}\n```\n"
        )
        self.git("add", ".")
        self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", "completed")
        self.path.write_text(self.path.read_text().replace("Old.", "Receipt."))
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertNotIn("HISTORICAL", result.stdout)

    def test_closing_active_plan_does_not_bypass_validation(self):
        self.path.write_text(self.path.read_text().replace("goal: legacy", "goal: legacy\nstatus: Done"))
        self.git("add", ".")
        self.assertEqual(self.check("--staged").returncode, 1)

    def test_history_status_is_explicit_and_unambiguous(self):
        for status in ["'Completed'", '"Released"', "Done", "archived"]:
            self.assertTrue(MODULE.is_historical(f"---\nstatus: {status}\n---\n"))
        for text in [
            "---\nstatus: In progress\n---\nCompleted task",
            "---\nstatus: Completed\nstatus: In progress\n---\n",
            "---\nstatus: Completed but acceptance open\n---\n",
            "# Historical\nstatus: Completed\n",
        ]:
            self.assertFalse(MODULE.is_historical(text))

    def test_legacy_dependency_amendment_requires_migration(self):
        self.path.write_text(self.path.read_text().replace("T-01", "T-02"))
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 1)
        self.assertIn("plan-graph", result.stderr)

    def test_new_plan_without_graph_is_rejected(self):
        new = self.path.with_name("new.md")
        new.write_text("# Not structured yet\n")
        self.git("add", ".")
        self.assertEqual(self.check("--staged").returncode, 1)

    def test_staged_content_not_unstaged_repair_is_validated(self):
        self.path.write_text(
            plan_fixture().replace("wave 2   T-04", "wave 0   T-04")
        )
        self.git("add", ".")
        self.path.write_text(plan_fixture())
        self.assertEqual(self.check("--staged").returncode, 1)
        self.git("add", ".")
        self.path.write_text("invalid unstaged work")
        self.assertEqual(self.check("--staged").returncode, 0)

    def test_revision_range_and_graph_removal(self):
        self.path.write_text(plan_fixture())
        self.git("add", ".")
        self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", "migrate")
        self.assertEqual(
            self.check("--base", "HEAD~1", "--head", "HEAD").returncode, 0
        )
        self.path.write_text("# Removed all structure\n")
        self.git("add", ".")
        self.assertEqual(self.check("--staged").returncode, 1)

    def test_git_errors_are_not_silently_skipped(self):
        self.assertEqual(
            self.check("--base", "missing-ref", "--staged").returncode, 1
        )

    def test_first_commit_still_checks_new_plans(self):
        self.git("checkout", "--orphan", "new-history")
        self.path.write_text(plan_fixture())
        self.git("add", ".")
        self.assertEqual(self.check("--staged").returncode, 0)
        self.path.write_text("# Incomplete new plan\n")
        self.git("add", ".")
        self.assertEqual(self.check("--staged").returncode, 1)


    def role_document(self, role, **fields):
        lines = ["---", "goal: legacy record", f"document_role: {role}"]
        lines += [f"{key}: {value}" for key, value in fields.items()]
        lines += ["---", "", f"# {role.title()} record", "", "Preserved prose."]
        return "\n".join(lines) + "\n"

    def test_redirect_and_reference_roles_are_exposed_separately(self):
        (self.root / "history").mkdir(exist_ok=True)
        (self.root / "history/closed.md").write_text("# Closed\n")
        for role, fields, label in [
            (
                "redirect",
                {
                    "redirect_to": "history/closed.md",
                    "redirect_basis": "Compacted into closed history",
                },
                "REDIRECT",
            ),
            (
                "reference",
                {
                    "reference_owner": "_docs/plans/owning-plan.md",
                    "reference_basis": "Non-executable overview",
                },
                "NOT_PLAN",
            ),
        ]:
            with self.subTest(role=role):
                self.path.write_text(self.role_document(role, **fields))
                self.git("add", ".")
                self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", role)
                self.path.write_text(
                    self.path.read_text().replace("Preserved prose.", "Preserved text.")
                )
                self.git("add", ".")
                result = self.check("--staged")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(label, result.stdout)
                self.assertNotIn("PASS", result.stdout)
                self.assertNotIn("HISTORICAL", result.stdout)

    def test_role_cannot_mask_three_execution_shapes(self):
        shapes = {
            "section-2": "\n## 2. Implementation Steps\n\nOne.\n",
            "task-table": (
                "\n| Task | Description | Closure condition |\n"
                "|---|---|---|\n| TASK-001 | Work | Outcome exists. |\n"
            ),
            "canonical-graph": (
                "\n### 2.5 Dependency Graph and Waves\n\n"
                "```plan-graph\n{}\n```\n"
            ),
        }
        for name, shape in shapes.items():
            with self.subTest(shape=name):
                self.path.write_text(
                    self.role_document(
                        "reference",
                        reference_owner="_docs/plans/owning-plan.md",
                        reference_basis="Non-executable overview",
                    )
                    + shape
                )
                self.git("add", ".")
                result = self.check("--staged")
                self.assertEqual(result.returncode, 1)
                self.assertIn("document_role contradicts", result.stderr)

    def test_role_cannot_mask_a_previously_canonical_plan(self):
        self.path.write_text(plan_fixture())
        self.git("add", ".")
        self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", "canonical")
        self.path.write_text(
            self.role_document(
                "reference",
                reference_owner="_docs/plans/owning-plan.md",
                reference_basis="Non-executable overview",
            )
        )
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 1)
        self.assertIn("canonical plan-graph", result.stderr)

    def test_role_requires_its_evidence_fields(self):
        cases = [
            ("redirect", {"redirect_basis": "Compacted"}, "redirect_to"),
            ("redirect", {"redirect_to": "closed.md"}, "redirect_basis"),
            ("reference", {"reference_basis": "Overview"}, "reference_owner"),
            ("reference", {"reference_owner": "owner.md"}, "reference_basis"),
        ]
        for role, fields, missing in cases:
            with self.subTest(role=role, missing=missing):
                self.path.write_text(self.role_document(role, **fields))
                self.git("add", ".")
                result = self.check("--staged")
                self.assertEqual(result.returncode, 1)
                self.assertIn(missing, result.stderr)

    def test_role_cannot_mask_legacy_task_header(self):
        text = self.role_document(
            "reference",
            reference_owner="_docs/plans/owning-plan.md",
            reference_basis="Non-executable overview",
        ) + (
            "\n| # | Task | Details | Status |\n"
            "|---|---|---|---|\n"
            "| 0.1 | Legacy work | Details | Done |\n"
        )
        self.path.write_text(text)
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 1)
        self.assertIn("document_role contradicts", result.stderr)

    def test_redirect_target_must_exist_and_be_repo_relative(self):
        for target, message in [
            ("missing.md", "not found"),
            ("../outside.md", "repository-relative"),
            ("/absolute.md", "repository-relative"),
        ]:
            with self.subTest(target=target):
                self.path.write_text(
                    self.role_document(
                        "redirect",
                        redirect_to=target,
                        redirect_basis="Compacted into closed history",
                    )
                )
                self.git("add", ".")
                result = self.check("--staged")
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)

    def test_redirect_url_is_allowed(self):
        self.path.write_text(
            self.role_document(
                "redirect",
                redirect_to="https://example.invalid/history/closed",
                redirect_basis="Immutable provenance URL",
            )
        )
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("REDIRECT", result.stdout)

    def test_frontmatter_fields_rejects_duplicates(self):
        with self.assertRaisesRegex(
            MODULE.GraphError, "duplicate frontmatter field: redirect_to"
        ):
            MODULE.frontmatter_fields(
                "---\nredirect_to: a\nredirect_to: b\n---\n"
            )

    def test_actual_role_records_are_explicitly_classified(self):
        cases = [
            (
                "_docs/ai-orchestration/plans/2026-09-20-21-01-plan-asma-8188-gate-rejection-role-slot-fence-recovery.md",
                "redirect",
                "REDIRECT",
            ),
            (
                "plan/fix-kontor-targetless-handoff-recovery-1.md",
                "redirect",
                "REDIRECT",
            ),
            (
                "_docs/editor/_shared/plans/2026-05-01-22-53-plan-editor-future-plans.md",
                "reference",
                "NOT_PLAN",
            ),
            (
                "_docs/editor/qnrs/backend/plans/2026-05-01-22-53-plan-qnreditor-adopus-prefill-summary.md",
                "reference",
                "NOT_PLAN",
            ),
        ]
        if not all((ROOT / path).is_file() for path, _, _ in cases):
            self.skipTest("external repository records are not part of this checkout")
        old = os.getcwd()
        os.chdir(ROOT)
        self.addCleanup(os.chdir, old)
        for path, role, label in cases:
            with self.subTest(path=path):
                text = (ROOT / path).read_text()
                self.assertEqual(MODULE.document_role(text), role)
                self.assertFalse(MODULE.has_graph_marker(text))
                got, _ = MODULE.validate_document_role(text, role, False)
                self.assertEqual(got, label)

    def test_actual_mixed_records_remain_execution_plans(self):
        cases = [
            (
                "_docs/editor/_shared/plans/2026-10-15-13-05-plan-onlyoffice-tag-inserter-three-plugin-split.md",
                6,
            ),
            (
                "_docs/editor/qnrs/backend/plans/2026-05-06-15-35-plan-qnreditor-adopus-response.md",
                41,
            ),
            (
                "_docs/editor/qnrs/cross/2026-08-23-00-00-plan-qnr-v2-importer-first-closure-handoff.md",
                7,
            ),
        ]
        if not all((ROOT / path).is_file() for path, _ in cases):
            self.skipTest("external repository records are not part of this checkout")
        for path, count in cases:
            with self.subTest(path=path):
                text = (ROOT / path).read_text()
                self.assertIsNone(MODULE.document_role(text))
                self.assertTrue(MODULE.has_execution_content(text))
                graph, _ = MODULE.load_plan(text)
                self.assertEqual(len(graph["tasks"]), count)
                masked = "---\ndocument_role: reference\n" + text[4:]
                with self.assertRaisesRegex(
                    MODULE.GraphError, "document_role contradicts"
                ):
                    MODULE.validate_document_role(masked, "reference", False)

    def test_missing_table_current_plan_still_fails(self):
        self.path.write_text(
            "---\ngoal: legacy\n---\n# Current plan\n\n"
            "## 2. Implementation Steps\n\n- Work item.\n"
        )
        self.git("add", ".")
        self.git("-c", "core.hooksPath=/dev/null", "commit", "-qm", "current")
        self.path.write_text(
            self.path.read_text().replace("Work item.", "Changed work item.")
        )
        self.git("add", ".")
        result = self.check("--staged")
        self.assertEqual(result.returncode, 1)
        self.assertIn("### 2.5", result.stderr)


def milestone_plan(graph: dict | None = None, governed: bool = False) -> str:
    """A milestone-strategy fixture; T-02 depends on T-01, T-04 on both."""
    surface = "kontor" if governed else "paseo"
    return plan_fixture(graph).replace(
        "orchestration: paseo",
        f"orchestration: {surface}\ndelivery_strategy: milestone",
    )


def unbind(graph: dict, *keys: str) -> dict:
    """Return the fixture with the named task rows honestly unbound."""
    for task in graph["tasks"]:
        if task["id"] in keys:
            task["jira"] = None
    return graph


class ScopedLaunchTests(unittest.TestCase):
    """A milestone admits on its rows, their closure and the epic only."""

    def test_scope_binds_its_depends_on_closure_and_nothing_else(self):
        outside = milestone_plan(unbind(graph_fixture(), "T-03", "T-04"))
        MODULE.load_plan(outside, require_bindings=True, scope=["T-02"])
        with self.assertRaisesRegex(MODULE.GraphError, "T-03: confirmed"):
            MODULE.load_plan(outside, require_bindings=True)
        closure = milestone_plan(unbind(graph_fixture(), "T-01"))
        with self.assertRaisesRegex(MODULE.GraphError, "T-01: confirmed"):
            MODULE.load_plan(closure, require_bindings=True, scope=["T-02"])

    def test_scoped_row_and_epic_still_need_bindings(self):
        row = milestone_plan(unbind(graph_fixture(), "T-02"))
        with self.assertRaisesRegex(MODULE.GraphError, "T-02: confirmed"):
            MODULE.load_plan(row, require_bindings=True, scope=["T-02"])
        graph = graph_fixture()
        graph["epic"]["jira"] = None
        with self.assertRaisesRegex(MODULE.GraphError, "epic: confirmed"):
            MODULE.load_plan(
                milestone_plan(graph), require_bindings=True, scope=["T-01"]
            )

    def test_governed_scope_needs_kontor_ids_on_its_closure(self):
        graph = graph_fixture()
        graph["epic"]["kontor_id"] = "k-epic"
        for task in graph["tasks"][:2]:
            task["kontor_id"] = f"k-{task['id']}"
        text = milestone_plan(graph, governed=True)
        MODULE.load_plan(text, require_bindings=True, scope=["T-02"])
        with self.assertRaisesRegex(MODULE.GraphError, "T-03: Kontor"):
            MODULE.load_plan(text, require_bindings=True, scope=["T-04"])

    def test_unknown_scope_task_refuses(self):
        with self.assertRaisesRegex(MODULE.GraphError, "unknown task IDs"):
            MODULE.load_plan(
                milestone_plan(), require_bindings=True, scope=["T-09"]
            )

    def test_scope_requires_exactly_one_milestone_strategy(self):
        text = milestone_plan()
        cases = {
            "absent": text.replace("delivery_strategy: milestone\n", ""),
            "other": text.replace("strategy: milestone", "strategy: epic"),
            "duplicate": text.replace(
                "delivery_strategy: milestone",
                "delivery_strategy: milestone\ndelivery_strategy: milestone",
            ),
        }
        for name, case in cases.items():
            with self.subTest(case=name):
                MODULE.load_plan(case, require_bindings=True)
                with self.assertRaisesRegex(MODULE.GraphError, "milestone"):
                    MODULE.load_plan(
                        case, require_bindings=True, scope=["T-01"]
                    )


class ScopedLaunchCliTests(unittest.TestCase):
    """The scoped receipt names its scope; misuse never prints PASS."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.plan = Path(directory.name) / "plan.md"
        self.plan.write_text(
            milestone_plan(unbind(graph_fixture(), "T-03", "T-04"))
        )

    def validate(self, *args: str) -> subprocess.CompletedProcess:
        """Run the canonical validator the hook and the CLI both call."""
        return subprocess.run(
            [
                sys_executable(),
                str(SCRIPT),
                "--project-key",
                KEY,
                "validate",
                *args,
            ],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_pass_line_names_scope_closure_and_unbound_rows(self):
        result = self.validate(
            "--require-bindings", "--tasks", "T-02", str(self.plan)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        digest = hashlib.sha256(self.plan.read_bytes()).hexdigest()
        self.assertEqual(
            result.stdout,
            f"PASS launch-ready scope=T-02 deps=T-01 {self.plan}: 4 tasks; "
            f"2 rows outside scope unbound; sha256={digest}\n",
        )
        root = self.validate(
            "--require-bindings", "--tasks", "T-01", str(self.plan)
        )
        self.assertIn("scope=T-01 deps=none ", root.stdout)
        self.assertIn("; 2 rows outside scope unbound;", root.stdout)

    def test_scope_misuse_refuses_without_pass(self):
        plan = str(self.plan)
        cases = {
            "no bindings": ("--tasks", "T-02", plan),
            "empty": ("--require-bindings", "--tasks", "", plan),
            "blank item": ("--require-bindings", "--tasks", "T-01,", plan),
            "duplicate": ("--require-bindings", "--tasks", "T-01,T-01", plan),
            "two plans": ("--require-bindings", "--tasks", "T-01", plan, plan),
            "unknown": ("--require-bindings", "--tasks", "T-09", plan),
        }
        for name, args in cases.items():
            with self.subTest(case=name):
                result = self.validate(*args)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertNotIn("PASS", result.stdout)
                self.assertIn("FAIL", result.stderr)


def sys_executable() -> str:
    """Use the interpreter running the test without PATH assumptions."""
    import sys

    return sys.executable


if __name__ == "__main__":
    unittest.main()

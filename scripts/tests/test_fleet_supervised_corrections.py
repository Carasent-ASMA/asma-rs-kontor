"""Supervised consequential corrections, native predecessors and Verified SWE."""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import uuid
from copy import deepcopy
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
sys.path.insert(0, str(Path(__file__).resolve().parent))

import test_fleet_lead_corrections as lead  # noqa: E402
from kontor_fleet import dispatch as d, verified_qa, watcher  # noqa: E402

PROBE_SUFFIX = lead.PROBE_SUFFIX
LEAD = lead.LEAD
GRANT = lead.GRANT
BINDING_SWE = "team/example/implement"
LEAD_STOP_ID = "msg_1798688021563_khh27hbgg"
WORKER_STOP_ID = "msg_1798688039648_l4l5kf2jg"
LEAD_CONTINUE_ID = "msg_1798689316398_ljqu1gbar"


def sha_text(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def sha_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def utc_after(seconds: int) -> str:
    moment = datetime.now(timezone.utc) + timedelta(seconds=seconds)
    return moment.strftime("%Y-%m-%dT%H:%M:%SZ")


def write_swe_bundle(
    bundle: Path,
    *,
    cwd: Path,
    commit: str,
    workspace: Path,
    workspace_commit: str,
    baseline: str | None = None,
    layout: str = "tracked",
    source_commit: str | None = None,
    manifest: str | None = None,
    workspace_digest: str | None = None,
    module_digest: str | None = None,
    mutate=None,
) -> tuple[str, str]:
    """Create one private canonical SWE bundle and return (digest, directive)."""
    bundle = bundle.resolve()
    if bundle.exists():
        shutil.rmtree(bundle)
    bundle.mkdir(mode=0o700)
    links = bundle / "links"
    links.mkdir(mode=0o700)
    workspace_target = workspace / "AGENTS.md"
    project_target = cwd / "AGENTS.md"
    for name, target in (("0001", workspace_target), ("0002", project_target)):
        (links / name).symlink_to(os.path.relpath(target, links))
    lines = [
        "Verified SWE v1",
        f"Checkout: {cwd}",
        f"Commit: {commit}",
        f"Workspace: {workspace}",
        f"Workspace-Commit: {workspace_commit}",
        f"Layout: {layout}",
    ]
    if baseline is not None:
        lines.append(f"Instruction-Baseline-Commit: {baseline}")
    if layout == "materialized":
        assert source_commit is not None and manifest is not None
        lines.append(f"Materialization-Source-Commit: {source_commit}")
        lines.append(f"Manifest-SHA256: {manifest}")
    lines.append(
        "Workspace-Guidance-Digest: "
        + (workspace_digest or "1" * 64)
    )
    lines.append(
        "Module-Guidance-Digest: "
        + (module_digest or "2" * 64)
    )
    lines.extend(
        [
            "",
            "# Verified SWE instructions",
            "",
            "Read the linked instructions before task work.",
            "",
            f"## Workspace instruction sources ({workspace})",
            "",
            f"- links/0001: AGENTS.md (sha256 {sha_file(workspace_target)})",
            "",
            f"## Project instruction sources ({cwd})",
            "",
            f"- links/0002: AGENTS.md (sha256 {sha_file(project_target)})",
            "",
        ]
    )
    text = "\n".join(lines)
    if mutate is not None:
        text = mutate(text)
    doc = bundle / "SWE.md"
    doc.write_text(text, encoding="utf-8")
    doc.chmod(0o600)
    digest = verified_qa.pin(bundle, cwd, commit, role="SWE")
    return digest, verified_qa.directive(bundle, digest, role="SWE")


def git(cwd: Path, *args: str) -> str:
    return subprocess.check_output(
        [
            "git",
            "-C",
            str(cwd),
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            *args,
        ],
        stderr=subprocess.DEVNULL,
    ).decode().strip()


class SweBundleGuardTests(unittest.TestCase):
    """Isolated SWE bundle validation, strict checkout and same-goal resumption."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="asma swe dispatcher ")
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.workspace = self.base / "workspace"
        self.workspace.mkdir(mode=0o700)
        git(self.workspace, "init", "-q", "-b", "main")
        (self.workspace / "AGENTS.md").write_text("# Workspace\n", encoding="utf-8")
        (self.workspace / "CLAUDE.md").write_text("@AGENTS.md\n", encoding="utf-8")
        git(self.workspace, "add", "AGENTS.md", "CLAUDE.md")
        git(self.workspace, "commit", "-qm", "workspace")
        self.workspace_commit = git(self.workspace, "rev-parse", "HEAD")

        self.repo = self.base / "repo"
        self.repo.mkdir(mode=0o700)
        git(self.repo, "init", "-q", "-b", "main")
        (self.repo / "AGENTS.md").write_text("# Project\n", encoding="utf-8")
        (self.repo / "CLAUDE.md").write_text("@AGENTS.md\n", encoding="utf-8")
        (self.repo / "code.txt").write_text("base\n", encoding="utf-8")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-qm", "base")
        self.original = git(self.repo, "rev-parse", "HEAD")
        self.cwd = self.base / "checkout"
        git(self.repo, "worktree", "add", "-q", "-b", "feature", str(self.cwd), self.original)
        (self.cwd / "code.txt").write_text("change\n", encoding="utf-8")
        git(self.cwd, "add", "code.txt")
        git(self.cwd, "commit", "-qm", "change")
        self.commit = git(self.cwd, "rev-parse", "HEAD")
        self.bundle = self.base / "bundle"
        self.digest, self.directive = write_swe_bundle(
            self.bundle,
            cwd=self.cwd,
            commit=self.commit,
            workspace=self.workspace,
            workspace_commit=self.workspace_commit,
        )
        self.place = {
            "cwd": str(self.cwd),
            "commit": self.commit,
            "swe_bundle": str(self.bundle),
            "swe_digest": self.digest,
        }

    def test_dependency_instructions_and_pinned_alias(self):
        folder = self.cwd / ".github/instructions"
        folder.mkdir(parents=True)
        rule = folder / "base.md"
        rule.write_text("guidance")
        alias = folder / "other.md"
        alias.symlink_to("base.md")
        guide = (self.cwd / "CLAUDE.md").rename(self.cwd / "GUIDE.md")
        (self.cwd / "CLAUDE.md").symlink_to(guide.name)
        git(self.cwd, "add", "GUIDE.md", "CLAUDE.md")
        (self.cwd / ".gitignore").write_text("node_modules/\nlocal/\n")
        git(self.cwd, "add", ".gitignore", ".github/instructions")
        git(self.cwd, "commit", "-qm", "pinned alias")
        head = git(self.cwd, "rev-parse", "HEAD")
        package = self.cwd / "node_modules/pkg"
        package.mkdir(parents=True)
        (package / "CLAUDE.md").write_text("dependency")
        verified_qa.writer_checkout(self.cwd, head)
        override = folder / "node_modules/pkg/CLAUDE.md"
        override.parent.mkdir(parents=True)
        override.write_text("override")
        with self.assertRaisesRegex(ValueError, "Ignored native"):
            verified_qa.writer_checkout(self.cwd, head)
        override.unlink()
        local = self.cwd / "local"
        local.mkdir()
        (local / "CLAUDE.md").write_text("override")
        with self.assertRaisesRegex(ValueError, "Ignored native"):
            verified_qa.writer_checkout(self.cwd, head)
        (local / "CLAUDE.md").unlink()
        for pinned in (rule, guide):
            saved = pinned.read_bytes()
            pinned.write_text("changed")
            with self.assertRaises(ValueError):
                verified_qa.writer_checkout(self.cwd, head, allow_work_changes=True)
            pinned.write_bytes(saved)

    def test_runtime_overrides_and_ordinary_files_are_distinct(self):
        for name in ("opencode.jsonc", "pkg/.mcp.json", "sub/.codex/config.toml"):
            self.assertTrue(verified_qa._swe_instruction_path(name), name)
        self.assertFalse(verified_qa._swe_instruction_path(".github/workflows/test.yml"))

    def test_pin_metadata_and_strict_checkout_bind_the_exact_identity(self):
        metadata = verified_qa.swe_metadata(
            self.bundle, self.cwd, self.commit, self.digest
        )
        self.assertEqual(metadata["Layout"], "tracked")
        self.assertEqual(metadata["Workspace"], str(self.workspace))
        self.assertIn("Verified SWE: before task work", self.directive)
        self.assertIn("swe_digest " + self.digest, self.directive)
        self.assertEqual(verified_qa.require_pin(self.place), self.digest)
        identity = verified_qa.writer_checkout(self.cwd, self.commit, baseline=self.original)
        self.assertEqual(identity["head"], self.commit)
        self.assertEqual(identity["branch"], "feature")
        self.assertEqual(identity["ref"], "refs/heads/feature")
        self.assertEqual(identity["root"], str(self.cwd))
        self.assertTrue(identity["git_dir"].endswith("/worktrees/checkout"))

    def test_strict_refuses_dirt_and_resume_preserves_only_writer_progress(self):
        (self.cwd / "code.txt").write_text("in progress\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Checkout is not clean"):
            verified_qa.writer_checkout(self.cwd, self.commit)
        resumed = verified_qa.writer_checkout(
            self.cwd, self.commit, allow_work_changes=True, baseline=self.original
        )
        self.assertEqual(resumed["head"], self.commit)
        self.assertEqual((self.cwd / "code.txt").read_text(), "in progress\n")
        # A descendant commit on the same attached branch is genuine progress.
        git(self.cwd, "add", "code.txt")
        git(self.cwd, "commit", "-qm", "writer progress")
        head = git(self.cwd, "rev-parse", "HEAD")
        resumed = verified_qa.writer_checkout(
            self.cwd, self.commit, allow_work_changes=True, baseline=self.original
        )
        self.assertEqual(resumed["head"], head)
        verified_qa.swe_metadata(self.bundle, self.cwd, self.commit, self.digest, resume=True)
        with self.assertRaises(ValueError):
            verified_qa.swe_metadata(self.bundle, self.cwd, self.commit, self.digest)
        # Detached HEAD and unrelated checked-out branches are refused.
        git(self.cwd, "checkout", "-q", "--detach", head)
        with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
            verified_qa.writer_checkout(
                self.cwd, self.commit, allow_work_changes=True, baseline=self.original
            )
        git(self.cwd, "checkout", "-q", "feature")

    def test_instruction_drift_worktree_index_history_and_ignored_are_refused(self):
        original = (self.cwd / "AGENTS.md").read_bytes()
        (self.cwd / "AGENTS.md").write_text("# Drift\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Instruction drift"):
            verified_qa.writer_checkout(
                self.cwd, self.commit, allow_work_changes=True, baseline=self.original
            )
        (self.cwd / "AGENTS.md").write_bytes(original)
        # A nested, differently cased instruction file is guarded at any depth.
        nested = self.cwd / "pkg" / "claude.md"
        nested.parent.mkdir()
        nested.write_text("# Nested\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Instruction drift"):
            verified_qa.writer_checkout(
                self.cwd, self.commit, allow_work_changes=True, baseline=self.original
            )
        nested.unlink()
        nested.parent.rmdir()
        # Staged instruction changes are refused by the status/index check.
        (self.cwd / "AGENTS.md").write_text("# Staged\n", encoding="utf-8")
        git(self.cwd, "add", "AGENTS.md")
        with self.assertRaisesRegex(ValueError, "Instruction drift"):
            verified_qa.writer_checkout(
                self.cwd, self.commit, allow_work_changes=True, baseline=self.original
            )
        git(self.cwd, "reset", "-q", "HEAD", "AGENTS.md")
        (self.cwd / "AGENTS.md").write_bytes(original)
        # Ignored local instruction overrides are refused even in strict mode.
        (self.cwd / ".gitignore").write_text("AGENTS.override.md\n", encoding="utf-8")
        git(self.cwd, "add", ".gitignore")
        git(self.cwd, "commit", "-qm", "allow ignored override")
        override = self.cwd / "AGENTS.override.md"
        override.write_text("# Hidden\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Ignored native instruction entries"):
            verified_qa.writer_checkout(
                self.cwd,
                git(self.cwd, "rev-parse", "HEAD"),
                allow_work_changes=True,
                baseline=self.original,
            )
        override.unlink()
        # Committed instruction history drift is refused even if reverted later.
        git(self.cwd, "checkout", "-q", "-b", "drift", self.commit)
        (self.cwd / "AGENTS.md").write_text("# Drift commit\n", encoding="utf-8")
        git(self.cwd, "add", "AGENTS.md")
        git(self.cwd, "commit", "-qm", "drift")
        (self.cwd / "AGENTS.md").write_bytes(original)
        git(self.cwd, "add", "AGENTS.md")
        git(self.cwd, "commit", "-qm", "revert")
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(
                self.cwd,
                self.commit,
                allow_work_changes=True,
                baseline=self.original,
            )

    def test_layout_metadata_and_link_custody_are_validated(self):
        # Layout must match the committed manifest presence.
        def materialized(text):
            lines = text.splitlines()
            lines[5] = "Layout: materialized"
            lines.insert(6, "Materialization-Source-Commit: " + self.workspace_commit)
            lines.insert(7, "Manifest-SHA256: " + "b" * 64)
            return "\n".join(lines) + "\n"

        digest, _ = write_swe_bundle(
            self.bundle,
            cwd=self.cwd,
            commit=self.commit,
            workspace=self.workspace,
            workspace_commit=self.workspace_commit,
            mutate=materialized,
        )
        with self.assertRaisesRegex(ValueError, "layout does not match"):
            verified_qa.swe_metadata(self.bundle, self.cwd, self.commit, digest)
        # A real materialized layout commits the manifest and source provenance.
        (self.cwd / ".github").mkdir()
        (self.cwd / ".github" / "agentic-config.lock.json").write_text("{}\n")
        git(self.cwd, "add", ".github/agentic-config.lock.json")
        git(self.cwd, "commit", "-qm", "materialized manifest")
        materialized_commit = git(self.cwd, "rev-parse", "HEAD")
        source = self.workspace_commit
        digest, _ = write_swe_bundle(
            self.bundle,
            cwd=self.cwd,
            commit=materialized_commit,
            workspace=self.workspace,
            workspace_commit=self.workspace_commit,
            layout="materialized",
            source_commit=source,
            manifest=sha_file(self.cwd / ".github/agentic-config.lock.json"),
        )
        metadata = verified_qa.swe_metadata(
            self.bundle, self.cwd, materialized_commit, digest
        )
        self.assertEqual(metadata["Layout"], "materialized")
        self.assertEqual(metadata["Materialization-Source-Commit"], source)
        identity = verified_qa.writer_checkout(
            self.cwd, materialized_commit
        )
        self.assertEqual(identity["head"], materialized_commit)
        # Link identity changes break the owner pin and metadata links.
        link = self.bundle / "links" / "0001"
        target = os.readlink(link)
        link.unlink()
        link.symlink_to(target)
        with self.assertRaisesRegex(ValueError, "owner pin"):
            verified_qa.swe_metadata(self.bundle, self.cwd, materialized_commit, digest)
        # QA and AUD pins stay separate and cannot use the SWE document.
        with self.assertRaises(ValueError):
            verified_qa.require_pin(
                dict(self.place, qa_bundle=str(self.bundle), qa_digest=digest)
            )



from test_fleet_native_handoff import fake_cli  # noqa: E402


POLICY = lead.POLICY.replace(
    "rules:\n", f"  {BINDING_SWE}: build\nrules:\n"
)
TOOLING = lead.TOOLING.replace(
    "slot_roles: {make: DEV, check: QA, chain: DEV}",
    "slot_roles: {make: DEV, check: QA, chain: DEV, implement: SWE}",
)


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class SupervisedCorrectionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.enterContext(
            patch.dict(os.environ, {"XDG_STATE_HOME": str(self.root / "state")})
        )
        self.cli = fake_cli(self)
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(lead.CLIENT)
        self.enterContext(patch.object(d, "_SEND_READBACK_SECONDS", 0))
        self.enterContext(patch.object(d, "_SWITCH_READBACK_SECONDS", 0))
        self.enterContext(patch.object(d.direct, "MAX_AGE", 600))
        self.enterContext(patch.dict(os.environ, {"PASEO_AGENT_ID": LEAD}))
        self.config = self.root / "orchestration"
        self.config.mkdir()
        (self.config / "orchestration.yml").write_text(lead.SELECTOR)
        (self.config / "fleet.yml").write_text(POLICY)
        (self.config / "tooling.yml").write_text(TOOLING)
        self.host = self.root / "host.yml"
        self.host.write_text(lead.HOST)

        self.cwd = self.root / "checkout"
        origin = self.root / "source-repo"
        origin.mkdir()
        self.git_at(origin, "init", "-q", "-b", "test")
        (origin / "base.txt").write_text("base\n")
        (origin / "AGENTS.md").write_text("# Module instructions\n")
        (origin / "CLAUDE.md").write_text("@AGENTS.md\n")
        self.git_at(origin, "add", "--", "base.txt", "AGENTS.md", "CLAUDE.md")
        self.git_at(origin, "commit", "-qm", "Base")
        self.original_commit = self.git_at(origin, "rev-parse", "HEAD")
        self.git_at(origin, "worktree", "add", "-q", "-b", "task", str(self.cwd))

        self.workspace = self.root / "workspace"
        self.workspace.mkdir()
        self.git_at(self.workspace, "init", "-q", "-b", "main")
        (self.workspace / "AGENTS.md").write_text("# Workspace instructions\n")
        (self.workspace / "CLAUDE.md").write_text("@AGENTS.md\n")
        self.git_at(self.workspace, "add", "AGENTS.md", "CLAUDE.md")
        self.git_at(self.workspace, "commit", "-qm", "Workspace")
        self.workspace_commit = self.git_at(self.workspace, "rev-parse", "HEAD")

        self.world = lead.World(self, self.root, self.cli, self.cwd)
        self.enterContext(
            patch.object(d.direct.subprocess, "run", self.world.run_cli)
        )
        native = Path(lead.FORMATTER_PATH)
        if native.is_file():
            resolved = native.resolve(strict=True)
            (self.cli / "formatter.js").symlink_to(resolved)
            formatter = (
                self.cli.parent
                / "server/dist/server/server/agent/provider-switch/handoff-context.js"
            )
            formatter.parent.mkdir(parents=True, exist_ok=True)
            formatter.symlink_to(resolved)
            sdk_claude = self.cli / "node_modules/@anthropic-ai/claude-agent-sdk"
            sdk_claude.mkdir(parents=True)
            (sdk_claude / "package.json").write_text(
                json.dumps({"type": "module", "exports": "./fixture.js"})
            )
            (sdk_claude / "fixture.js").write_text(lead.CLAUDE_SDK)
            tool = self.cli / "opencode"
            tool.write_text("#!" + sys.executable + "\n" + lead.OPENCODE_TOOL)
            tool.chmod(0o700)
            self.enterContext(
                patch.dict(
                    os.environ,
                    PATH=str(self.cli) + os.pathsep + os.environ.get("PATH", ""),
                )
            )
        self.world.write()

    def git_at(self, cwd: Path, *args: str) -> str:
        return subprocess.check_output(
            [
                "git",
                "-C",
                str(cwd),
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgsign=false",
                *args,
            ],
            stderr=subprocess.DEVNULL,
        ).decode().strip()

    @property
    def project(self) -> str:
        return d.guidance._config(self.root)[0]

    @property
    def policy_hash(self) -> str:
        return hashlib.sha256(
            (self.config / "fleet.yml").read_bytes()
        ).hexdigest()

    def state(self, goal: str) -> dict:
        return d._read_state(self.project, goal, observe=True)

    def route(self, binding: str = BINDING_SWE, *, unavailable=(), excluded=()):
        self.world.write()
        return d.direct.resolve_direct(
            self.root,
            self.host,
            binding,
            unavailable_accounts=tuple(unavailable),
            excluded_vendors=tuple(excluded),
        )

    def mode(self, provider: str) -> str:
        return d._policy(self.root, BINDING_SWE, "SWE")["modes"][provider]

    def commit_file(self, name: str, text: str) -> str:
        (self.cwd / name).write_text(text)
        return self.world.commit_file(name, text)

    def write_assignment(self, goal, role, operation, risk, brief) -> Path:
        path = self.root / f"{goal}.assignment.json"
        path.write_text(
            json.dumps(
                dict(
                    goal_id=goal,
                    role=role,
                    operation=operation,
                    risk=risk,
                    brief=brief,
                )
            )
        )
        return path

    def write_placement(
        self,
        goal: str,
        *,
        commit: str,
        bundle: Path | None,
        digest: str | None,
        correction: dict | None = None,
        task: str = "SYN-2",
        ticket_topic: str | None = None,
        epic: str = "SYN-1",
        expires: str | None = None,
    ) -> Path:
        place = {
            "cwd": str(self.cwd),
            "commit": commit,
            "project_id": "p",
            "workspace_id": "w",
            "task": task,
            "expires_at": expires or lead.EXPIRES,
        }
        if ticket_topic is not None:
            place["ticket_topic"] = ticket_topic
        else:
            place["epic"] = epic
        if bundle is not None:
            place["swe_bundle"] = str(bundle)
            place["swe_digest"] = digest
        if correction is not None:
            place["correction"] = correction
        path = self.root / f"{goal}.placement.json"
        path.write_text(json.dumps(place))
        return path

    def deliver(
        self,
        assignment: Path,
        placement: Path,
        *,
        binding: str = BINDING_SWE,
        excluded: tuple[str, ...] = (),
        unavailable: tuple[str, ...] = (),
        supervise: bool = True,
    ):
        self.world.write()
        return d.dispatch(
            self.root,
            self.host,
            binding,
            assignment,
            placement,
            unavailable,
            excluded,
            lambda *_: None,
            supervise=supervise,
            watch_grant=lambda *_: self.world.grant,
        )

    def finish(self, worker: str, text: str) -> None:
        """Complete the current worker turn with a native assistant message ID."""
        agent = self.world.agents[worker]
        self.world.add_entry(
            agent,
            dict(
                type="assistant_message",
                messageId=str(uuid.uuid4()),
                text=text,
            ),
            agent["current_turn"],
            metrics=True,
        )
        agent["status"] = "idle"
        agent["lastError"] = None
        self.world.write()

    def record(
        self,
        goal: str,
        *,
        outcome: str = "failed",
        executor: str | None = None,
        verifier: str | None = None,
        evidence: dict | None = None,
        assignment_id: str | None = None,
    ) -> tuple[dict, str]:
        assignment_id = assignment_id or self.state(goal)["attempts"][-1]["assignment_id"]
        executor = executor or str(uuid.uuid4())
        verifier = verifier or str(uuid.uuid4())
        while verifier == executor:
            verifier = str(uuid.uuid4())
        fields = dict(
            assignment_id=assignment_id,
            outcome=outcome,
            executor=executor,
            verifier=verifier,
        )
        evidence_path = self.root / f"{goal}.evidence.json"
        evidence_path.write_text(
            json.dumps(dict(fields, evidence=evidence or {"check": goal}))
        )
        result_path = self.root / f"{goal}.result.json"
        result_path.write_text(json.dumps(dict(fields, evidence_path=str(evidence_path))))
        result = d.guidance.record(self.root, result_path)
        return result, sha_file(evidence_path)

    def record_failed_guidance(
        self,
        goal: str,
        *,
        role: str,
        operation: str,
        risk: str,
        brief: str,
        route: dict,
        executor: str,
        verifier: str,
        evidence: dict,
        reassess=False,
    ) -> dict:
        self.original_deadline = evidence.pop("deadline", None) or utc_after(7200)
        baseline = evidence.pop("baseline", self.original_commit)
        brief += f"\nBaseline: {baseline}\nExpires: {self.original_deadline}\n"
        assignment = self.write_assignment(goal, role, operation, risk, brief)
        prepared = d.guidance.prepare(self.root, route, assignment)
        evidence_path = self.root / f"{goal}.failed-evidence.json"
        fields = dict(
            assignment_id=prepared["assignment_id"],
            outcome="failed",
            executor=executor,
            verifier=verifier,
        )
        if reassess:
            original = self.root / f"{goal}.verified.json"
            verified = dict(fields, outcome="verified")
            original.write_text(json.dumps(dict(verified, evidence={"check": "initial pass"})))
            request = self.root / f"{goal}.initial-result.json"
            request.write_text(json.dumps(dict(verified, evidence_path=str(original))))
            d.guidance.record(self.root, request)
            fields["original_evidence_hash"] = sha_file(original)
        evidence_path.write_text(json.dumps(dict(fields, evidence=evidence)))
        result_path = self.root / f"{goal}.failed-result.json"
        result_path.write_text(
            json.dumps(dict(fields, evidence_path=str(evidence_path)))
        )
        if reassess:
            result_path.write_text(json.dumps(dict(fields, evidence_path=str(evidence_path),
                                                   original_evidence_path=str(original))))
        recorded = d.guidance.record(self.root, result_path)
        self.assertTrue(recorded["recorded"])
        return {
            "prepared": prepared,
            "assignment_id": prepared["assignment_id"],
            "evidence_hash": sha_file(evidence_path),
        }

    def native_worker(
        self,
        *,
        title: str,
        prompt: str,
        terminal: str,
        hints: tuple[str, ...] = (),
        task: str = "SYN-2",
        epic: str = "SYN-1",
        provider: str = "codex",
        model: str = "model-r",
        mode: str = "auto-review",
        effort: str = "high",
        identity: str | None = None,
        operator: tuple[str, str] | None = None,
    ) -> str:
        identity = identity or str(uuid.uuid4())
        self.world.worker(
            identity,
            title,
            dict(
                task=task,
                role="SWE",
                orchestration="paseo-direct",
                epic=epic,
            ),
            provider=provider,
            model=model,
            mode=mode,
            effort=effort,
            parent=LEAD,
        )
        agent = self.world.agents[identity]
        prompt_id = str(uuid.uuid4())
        self.world.add_entry(
            agent, self.world.peer(LEAD, prompt, prompt_id), "original-turn"
        )
        if operator is not None:
            message_id, text = operator
            self.world.add_entry(
                agent,
                dict(
                    type="user_message",
                    messageId=message_id,
                    clientMessageId=message_id,
                    text=text,
                ),
                "operator-turn",
            )
        self.world.add_entry(
            agent,
            dict(
                type="tool_call",
                name="shell",
                callId="original-call",
                status="completed",
                error=None,
                detail=dict(type="shell", cwd=str(self.cwd), exitCode=0, command="true"),
            ),
            "original-turn",
        )
        self.world.add_entry(
            agent,
            dict(type="assistant_message", text=terminal),
            "original-turn",
        )
        for index, hint in enumerate(hints, 1):
            self.world.add_entry(
                agent,
                self.world.peer(LEAD, hint, str(uuid.uuid4())),
                f"hint-{index}",
            )
        self.world.close_worker(identity)
        return identity

    def native_bundle_and_intent(
        self,
        *,
        goal: str,
        original_goal: str,
        original_route: dict,
        worker: str,
        rejected_commit: str,
        original_commit: str,
        findings: str,
        title: str,
        history: list[dict] | None = None,
        round_number: int = 1,
        expires_seconds: int = 3600,
        original_expires_seconds: int = 7200,
        remaining_budget: int | None = None,
        message_id: str | None = None,
        workspace_digest: str | None = None,
        module_digest: str | None = None,
        failed_goal_id: str | None = None,
        original_expires_at: str | None = None,
    ) -> tuple[Path, Path, dict]:
        wd = workspace_digest or ("3" * 64)
        md = module_digest or ("4" * 64)
        bundle = self.root / f"{goal}-bundle"
        digest, directive = write_swe_bundle(
            bundle,
            cwd=self.cwd,
            commit=rejected_commit,
            workspace=self.workspace,
            workspace_commit=self.workspace_commit,
            baseline=original_commit,
            workspace_digest=wd,
            module_digest=md,
        )
        brief = (
            f"{title}\n"
            f"Findings: {findings}\n"
            f"Rejected revision: {rejected_commit}\n"
            f"{directive}"
        )
        assignment = self.write_assignment(
            goal, "SWE", "implementation", "consequential", brief
        )
        route = original_route
        intent = {
            "id": f"correction-{goal}",
            "failed_assignment_id": history[-1]["assignment_id"],
            "failed_goal_id": (
                failed_goal_id
                if failed_goal_id is not None
                else history[-1].get("_failed_goal_id", original_goal)
            ),
            "evidence": history[-1]["evidence"],
            "evidence_path": str(next(path for path in self.root.glob("*evidence.json")
                                      if sha_file(path) == history[-1]["evidence"])),
            "rejected_commit": rejected_commit,
            "findings": findings,
            "prior_owner": LEAD,
            "slot": d.guidance._hash(["p", "w"]),
            "risk": "consequential",
            "original_expires_at": original_expires_at or self.original_deadline,
            "remaining_budget": (
                remaining_budget
                if remaining_budget is not None
                else expires_seconds
            ),
            "rejection_history": [
                {k: v for k, v in item.items() if not k.startswith("_")}
                for item in (history or [])
            ],
            "agent_id": worker,
            "role": "SWE",
            "operation": "implementation",
            "account": route["account"],
            "provider": route["provider"],
            "model": route["model"],
            "effort": route["effort"],
            "mode": self.mode(route["provider"]),
            "binding_key": BINDING_SWE,
            "policy_hash": route["policy_hash"],
            "original_commit": original_commit,
            "round": round_number,
            "workspace_guidance_digest": wd,
            "module_guidance_digest": md,
        }
        if round_number >= 2:
            intent["recovery_authorization"] = dict(
                owner=LEAD, worker=worker, goal=goal, evidence=intent["evidence"],
                reason="New independent evidence identifies the remaining defect.")
        if message_id is not None:
            intent["message_id"] = message_id
        placement = self.write_placement(
            goal,
            commit=rejected_commit,
            bundle=bundle,
            digest=digest,
            correction=intent,
            expires=utc_after(expires_seconds),
        )
        return assignment, placement, intent

    def make_native_case(
        self,
        *,
        separate_catalog: bool = False,
        reassess=False,
        baseline=None,
        original_goal: str = "asma-9866-writer-instructions-01",
        correction_goal: str = "asma-9866-writer-instructions-02",
        findings: str = "B1 staged workspace entries",
        hints: tuple[str, ...] = ("Loose hint one",),
        terminal: str = "Implemented and committed the change.",
        rejected_name: str = "rejected.txt",
        rejected_text: str = "rejected work\n",
        message_id: str | None = None,
        operator: tuple[str, str] | None = None,
    ) -> dict:
        worker = str(uuid.uuid4())
        route = self.route()
        title = "SWE • SYN-2 • Supervised corrections"
        rejected = self.commit_file(rejected_name, rejected_text)
        placement_proof = {}
        if separate_catalog:
            self.world.cwd = self.workspace
            placement_proof = {"module_placement": {
                "catalog": str(self.workspace), "catalog_commit": self.workspace_commit,
                "module": str(self.cwd),
            }}
        failed = self.record_failed_guidance(
            original_goal,
            role="SWE",
            operation="implementation",
            risk="consequential",
            brief=f"{title}\nOriginal implementation.",
            route=route,
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"check": "initial", "revision": rejected, **placement_proof,
                      "baseline": baseline or self.original_commit},
            reassess=reassess,
        )
        self.native_worker(
            title=title,
            prompt=failed["prepared"]["prompt"],
            terminal=terminal,
            hints=hints,
            provider=route["provider"],
            model=route["model"],
            mode=self.mode(route["provider"]),
            effort=route["effort"],
            identity=worker,
            operator=operator,
        )
        history = [
            {
                "assignment_id": failed["assignment_id"],
                "goal_id": original_goal,
                "evidence": failed["evidence_hash"],
                "rejected_commit": rejected,
                "findings": findings,
                "round": 1,
            }
        ]
        message_id = message_id or str(uuid.uuid4())
        assignment, placement, intent = self.native_bundle_and_intent(
            goal=correction_goal,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected,
            original_commit=self.original_commit,
            findings=findings,
            title="SWE • SYN-2 • Correct findings",
            history=history,
            message_id=message_id,
        )
        if separate_catalog:
            placement_data = json.loads(placement.read_text())
            placement_data["correction"].update(placement_proof)
            placement.write_text(json.dumps(placement_data))
        return dict(
            worker=worker,
            route=route,
            title=title,
            failed=failed,
            rejected=rejected,
            findings=findings,
            history=history,
            assignment=assignment,
            placement=placement,
            intent=intent,
            original_goal=original_goal,
            correction_goal=correction_goal,
            message_id=message_id,
        )

    def test_synthetic_native_incident_correction_reaches_original_engineer(self):
        original_goal = "asma-9866-writer-instructions-01"
        correction_goal = "asma-9866-writer-instructions-02"
        worker = str(uuid.uuid4())
        route = self.route()
        title = "SWE • SYN-2 • Supervised corrections"
        original_brief = f"{title}\nOriginal implementation."
        rejected = self.commit_file("rejected.txt", "rejected work\n")
        failed = self.record_failed_guidance(
            original_goal,
            role="SWE",
            operation="implementation",
            risk="consequential",
            brief=original_brief,
            route=route,
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"check": "initial", "revision": rejected},
        )
        self.native_worker(
            title=title,
            prompt=failed["prepared"]["prompt"],
            terminal="Implemented and committed the change.",
            hints=("Loose hint one", "Loose hint two"),
            provider=route["provider"],
            model=route["model"],
            mode=self.mode(route["provider"]),
            effort=route["effort"],
            identity=worker,
        )
        findings = "B1 staged workspace entries; B2 nested aliased instruction paths"
        history = [
            {
                "assignment_id": failed["assignment_id"],
                "goal_id": original_goal,
                "evidence": failed["evidence_hash"],
                "rejected_commit": rejected,
                "findings": findings,
                "round": 1,
            }
        ]
        message_id = str(uuid.uuid4())
        assignment, placement, intent = self.native_bundle_and_intent(
            goal=correction_goal,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected,
            original_commit=self.original_commit,
            findings=findings,
            title="SWE • SYN-2 • Correct findings",
            history=history,
            message_id=message_id,
        )
        before = set(self.world.agents)
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(set(self.world.agents), before)
        state = self.state(correction_goal)
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(state["correction_intent_id"], intent["id"])
        self.assertEqual(state["correction_proof"]["agent_id"], worker)
        self.assertEqual(state["correction_proof"]["native"], True)
        self.assertEqual(
            state["correction_proof"]["failed_assignment_id"],
            failed["assignment_id"],
        )
        self.assertEqual(state["attempts"][-1]["correction"]["message_id"], message_id)
        messages = self.world.agents[worker]["messages"]
        kinds = [m["kind"] for m in messages]
        self.assertEqual(kinds, ["ready", "order"])
        self.assertEqual(messages[0]["message_id"], message_id)
        self.assertTrue(
            messages[1]["text"].startswith("SWE • SYN-2 • Correct findings\n")
        )
        self.assertIn(findings, messages[1]["text"])
        self.assertIn(rejected, messages[1]["text"])
        self.assertIn("swe_digest ", messages[1]["text"])
        # No replacement worker can be started and native labels are preserved.
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(state["attempts"][-1]["correction"]["labels"]["role"], "SWE")
        self.assertNotIn("operation", state["attempts"][-1]["correction"]["labels"])
        self.assertNotIn("attempt", state["attempts"][-1]["correction"]["labels"])
        self.assertEqual(state["swe_identity"]["branch"], "task")

    def transport_recovery(self, worker, goal, *, other_agents=0, held=False):
        self.world.fail_turn(
            worker, "[System Error] Connection reset by peer\n\ncode: unknown"
        )
        before_agents = set(self.world.agents)
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: GRANT,
                watch_grant=lambda *_: GRANT,
            )
        state = self.state(goal)
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(len(self.world.agents), 1 + other_agents)
        self.assertEqual(self.world.agents[worker]["provider"], "codex")
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(state["swe_identity"]["branch"], "task")
        steps = state["recovery"]["attempts"]
        if held:
            self.assertEqual(steps, [])
            return
        self.assertEqual(len(steps), 1)
        step = steps[0]
        self.assertEqual(step["reason"], "transport")
        self.assertIs(step["allow_descendant"], True)
        self.assertIn("resume", step)
        self.assertIn("accepted_id", step)
        self.assertIn(
            results[0]["status"] if results else "accepted",
            ("accepted", "history_unconfirmed"),
        )
        return step

    def test_unrelated_recovery(self):
        case = self.make_native_case(hints=())
        old = self.write_assignment("old", "SWE", "implementation", "consequential",
                                    "SWE • SYN-9 • Separate job")
        pin = d.guidance.prepare(self.root, self.route(), old)
        old.unlink()
        other = self.native_worker(title="SWE • SYN-9 • Separate job", task="SYN-9",
                                   prompt=pin["prompt"], terminal="Done")
        self.record("old", assignment_id=pin["assignment_id"], executor=other)
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        self.world.process_requests()
        with d.guidance._history(self.project) as db:
            db.execute("INSERT INTO pin_work VALUES (?,?,?)", (pin["assignment_id"],
                       pin["prompt_hash"], d.guidance.work_hash("SWE", "SYN-9")))
        self.transport_recovery(case["worker"], case["correction_goal"], other_agents=1)

    def test_old_unlabelled_rejection_retains_the_same_scope(self):
        self.old_order("SYN-2", visible=False)

    def test_old_unlabelled_rejection_survives_a_risk_change(self):
        self.old_order("SYN-2", visible=True)

    def test_visible_legacy_order_releases_another_ticket(self):
        self.old_order("SYN-9", visible=True)

    def old_order(self, ticket, *, visible):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("prior-direct", "DEV", "implementation", "consequential",
                                    f"DEV • {ticket} • Historical task")
        pin = d.guidance.prepare(self.root, route, old)
        old.unlink()
        worker = str(uuid.uuid4())
        self.record("prior-direct", executor=worker, assignment_id=pin["assignment_id"])
        if visible:
            self.native_worker(title=f"DEV • {ticket} • Historical task", identity=worker, task=ticket,
                               prompt=pin["prompt"], terminal="Submitted")
            self.world.agents[worker]["labels"]["role"] = "DEV"
            self.world.archive_worker(worker)
        with d.guidance._history(self.project) as db:
            db.execute("DROP TABLE pin_work")
            db.execute("DROP TABLE IF EXISTS legacy_pins")
        risk = "routine" if visible and ticket == "SYN-2" else "consequential"
        job = self.write_assignment("next", "DEV", "implementation", risk, lead.BUILD_BRIEF)
        place = self.write_placement("next", commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        if ticket == "SYN-2":
            with self.assertRaisesRegex(ValueError, "explicit correction"):
                self.deliver(job, place, binding=lead.BINDING_BUILD)
            self.assertFalse(self.world.requests())
        else:
            self.assertEqual(self.deliver(job, place, binding=lead.BINDING_BUILD)["status"], "accepted")

    def test_consequential_order_binds_verifier_and_worker(self):
        job = self.write_assignment("one", "DEV", "implementation", "consequential", lead.BUILD_BRIEF)
        place = self.write_placement("one", commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        self.deliver(job, place, binding=lead.BINDING_BUILD)
        worker = self.state("one")["attempts"][-1]["agent_id"]
        for executor, verifier in ((str(uuid.uuid4()), worker), (worker, LEAD), (worker, "alias")):
            with self.assertRaisesRegex(ValueError, "independent"):
                self.record("one", executor=executor, verifier=verifier, outcome="verified")

    def test_pre_upgrade(self):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("syn-9-old", "DEV", "implementation", "routine",
                                    "DEV • SYN-9 • Historical task")
        pin = d.guidance.prepare(self.root, route, old)
        old.unlink()
        with d.guidance._history(self.project) as db:
            db.execute("DROP TABLE pin_work")
            db.execute("DROP TABLE IF EXISTS legacy_pins")
        job = self.write_assignment("new", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        place = self.write_placement("new", commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        self.assertEqual(self.deliver(job, place, binding=lead.BINDING_BUILD)["status"], "accepted")
        self.assertIn(pin["assignment_id"], d.guidance._inventory(self.root)["unclassified"])
        with d.guidance._history(self.project) as db:
            self.assertIn(pin["assignment_id"], d._unresolved_work(db, "DEV", "SYN-9", None, set()))

    def test_parked_message_preserves_authority_and_one_episode(self):
        from kontor_fleet import lifecycle
        for count in (2, 3, 4):
            for delegation in (True, False, "stopped"):
                with self.subTest(count=count, delegation=delegation):
                    db = sqlite3.connect(":memory:")
                    self.addCleanup(db.close)
                    db.execute("CREATE TABLE dispatch(goal TEXT, body TEXT)")
                    lineage = [[str(i), "prior", "digest"] for i in range(count - 1)]
                    state = dict(phase="accepted", attempts=[dict(assignment_id="last")],
                                 delivery=dict(id="plan"),
                                 correction_proof=dict(lineage=lineage, prior_owner="lead"))
                    db.execute("INSERT INTO dispatch VALUES (?,?)", ("order", json.dumps(state)))
                    with patch.object(lifecycle, "extension", return_value=delegation,
                                      side_effect=ValueError("stopped") if delegation == "stopped" else None):
                        first, again = [d.legacy.park(db, "order", "last", "failure") for _ in range(2)]
                    self.assertTrue(first["escalated"])
                    self.assertEqual(again, dict(first, escalated=False))
                    self.assertEqual(db.execute("SELECT count(*) FROM parked_work").fetchone(), (1,))
                    if count >= 4 and delegation is not True:
                        self.assertEqual(first["status"], "needs_human")
                        self.assertIn("No further correction", first["note"])
                        self.assertIn("recommendation", first["note"])
                        self.assertNotIn("exhausted", first["note"])
                    else:
                        self.assertEqual(first["status"], "parked")
                        self.assertIn("active authority", first["note"])
                        self.assertIn("changed strategy", first["note"])
                        self.assertIn("one follow-up", first["note"])

    def test_second_rejection_parks_once(self):
        self.consecutive_rejections("park")

    def test_automatic_fallback_favors_original(self):
        self.auto_builder("original")

    def test_automatic_fallback_reuses_idle_session(self):
        self.auto_builder("idle")

    def running_parent(self):
        before = d._rows

        def listed(*args):
            rows = before(*args)
            if args[0] == "ls" and "--label" not in args and rows:
                rows.append(dict(id=LEAD, workspaceId=rows[0]["workspaceId"],
                                 labels=dict(role="LSA"), status="running", waitingOn=0))
            return rows

        self.enterContext(patch.object(d, "_rows", side_effect=listed))

    def test_automatic_fallback_allows_its_live_supervisor(self):
        self.running_parent()
        self.auto_builder("fresh")

    def test_only_the_busy_parent_is_exempt(self):
        seat = dict(id=LEAD, workspaceId="w", labels=dict(role="LSA"), status="running", waitingOn=0)
        with patch.object(d, "_rows", return_value=[seat]):
            for change in (dict(id=str(uuid.uuid4())), dict(labels=dict(role="DEV")), dict(waitingOn=1)):
                with self.subTest(change=change), self.assertRaises(ValueError), patch.dict(seat, change):
                    d._vacant(dict(workspace_id="w"), "SWE", set(), coordinating_parent=LEAD)

    def test_closed_verified_swe_reuses_original_session(self):
        self.running_parent()
        bundle = self.root / "bundle"
        digest, directive = write_swe_bundle(
            bundle, cwd=self.cwd, commit=self.original_commit, workspace=self.workspace,
            workspace_commit=self.workspace_commit)
        for goal in ("initial", "followup"):
            job = self.write_assignment(goal, "SWE", "implementation", "consequential",
                                        f"SWE • SYN-2 • {goal}\n{directive}")
            place = self.write_placement(goal, commit=self.original_commit, bundle=bundle, digest=digest)
            self.assertEqual(self.deliver(job, place)["status"], "accepted")
            worker, = self.world.agents
            self.world.process_requests()
            self.finish(worker, "Finished")
            self.record(goal, executor=worker, outcome="verified")
            self.world.close_worker(worker)
            self.world.write()

    def test_automatic_fallback_creates_once(self):
        self.auto_builder("fresh")

    def test_automatic_fallback_reconciles_interrupted_launch(self):
        self.auto_builder("interrupted")

    def test_automatic_fallback_refuses_busy_worker(self):
        self.auto_builder("busy")

    def auto_builder(self, mode):
        case = self.make_native_case(hints=())
        original = case["worker"]
        seat = self.world.agents[original]
        target = original
        if mode == "busy":
            seat.update(status="running", activeTurn=dict(turnId="busy"))
            self.world.write()
        elif mode != "original":
            self.world.archive_worker(original)
        if mode == "idle":
            target = str(uuid.uuid4())
            self.world.worker(target, seat["title"], seat["labels"], parent=LEAD,
                              **{k: seat[k] for k in ("provider", "model", "effort", "mode")})
            self.world.write()
        place = json.loads(case["placement"].read_text())
        intent = place["correction"]
        intent.pop("message_id")
        intent["recovery_authorization"] = dict(
            owner=LEAD, worker="auto", goal=case["correction_goal"],
            evidence=intent["evidence"], reason="Use existing authority on terminal unavailability.")
        case["placement"].write_text(json.dumps(place))
        def run():
            return self.deliver(case["assignment"], case["placement"])
        if mode == "busy":
            with self.assertRaisesRegex(ValueError, "settled|busy"):
                run()
            self.assertEqual(set(self.world.agents), {original})
            self.assertFalse(self.world.requests())
            return
        if mode == "interrupted":
            start = d._start
            def stop(*args):
                start(*args)
                raise RuntimeError("lost acknowledgement")
            with patch.object(d, "_start", side_effect=stop), self.assertRaises(RuntimeError):
                run()
            self.assertEqual(len(self.world.agents), 2)
        self.assertEqual(run()["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1 if mode == "original" else 2)
        if mode in ("fresh", "interrupted"):
            target, = set(self.world.agents) - {original}
        state = self.state(case["correction_goal"])
        self.assertEqual(state["attempts"][-1]["agent_id"], target)
        self.assertEqual(state["correction_proof"]["agent_id"], target)
        self.assertEqual(state["correction_proof"]["original_expires_at"], self.original_deadline)
        self.assertEqual([m["kind"] for m in self.world.agents[target]["messages"]], ["ready", "order"])
        self.finish(target, "Corrected.")
        self.record(case["correction_goal"], executor=target, outcome="verified")
        with d.guidance._history(self.project) as db:
            self.assertIn(intent["failed_assignment_id"], d._closed_orders(db))

    def test_archived_replacement(self):
        case = self.make_native_case(hints=())
        original = case["worker"]
        self.world.archive_worker(original)
        target = str(uuid.uuid4())
        seat = self.world.agents[original]
        self.world.worker(target, seat["title"], seat["labels"], parent=LEAD,
                          **{k: seat[k] for k in ("provider", "model", "effort", "mode")})
        self.world.close_worker(target)
        place = json.loads(case["placement"].read_text())
        intent = place["correction"]
        decision = dict(owner=LEAD, worker=target, goal=case["correction_goal"],
                        evidence=intent["evidence"], reason="Archived with terminal result")
        intent["recovery_authorization"] = dict(decision, owner=target)
        case["placement"].write_text(json.dumps(place))
        with self.assertRaises(ValueError):
            self.deliver(case["assignment"], case["placement"])
        self.assertFalse(self.world.requests())
        intent["recovery_authorization"] = decision
        case["placement"].write_text(json.dumps(place))
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        state = self.state(case["correction_goal"])
        self.assertEqual(state["attempts"][-1]["agent_id"], target)
        self.assertEqual(state["correction_proof"]["original_agent_id"], original)
        self.assertEqual(self.world.agents[original]["messages"], [])
        self.assertEqual(state["correction_proof"]["original_expires_at"], self.original_deadline)
        self.finish(target, "Corrected.")
        for invalid in (original, LEAD, "a display name"):
            with self.assertRaisesRegex(ValueError, "independent"):
                self.record(case["correction_goal"], executor=target, outcome="verified", verifier=invalid)
        self.record(case["correction_goal"], executor=target, outcome="verified")
        with d.guidance._history(self.project) as db:
            self.assertIn(intent["failed_assignment_id"], d._closed_orders(db))

    def test_consecutive_rejections_keep_original_engineer_and_history(self):
        self.consecutive_rejections()

    def test_correction_after_transport_recovery(self):
        self.consecutive_rejections("resume")

    def test_changed_recovery_message_refused(self):
        self.consecutive_rejections("tampered")

    def test_unsent_inconclusive_is_never_released(self):
        case = self.make_native_case(hints=())
        pin = case["failed"]["prepared"]
        goal = case["original_goal"]
        attempt = dict(assignment_id=pin["assignment_id"], prompt_hash=pin["prompt_hash"])
        state = dict(phase="placing", attempts=[attempt])
        with d.guidance._history(self.project) as db:
            self.assertEqual(d._settled_unsent(db, goal, state), attempt)
            db.execute("UPDATE results SET outcome='inconclusive'")
            self.assertIsNone(d._settled_unsent(db, goal, state))

    def test_changed_ready_response_cannot_release_another_order(self):
        self.retry_unsent(True, change="answer")

    def test_side_branch_cannot_prove_the_rejection_lineage(self):
        revision = self.commit_file("earlier.txt", "change")
        other = self.git_at(self.cwd, "commit-tree", "HEAD^{tree}", "-m", "unrelated")
        deadline = utc_after(900)
        validated = dict(history=[dict(rejected_commit=other)], original_commit=revision,
                         original_expires_at=deadline)
        with self.assertRaisesRegex(ValueError, "baseline continuity"):
            d._native_limits(dict(cwd=str(self.cwd)), validated,
                             [f"Baseline: {revision}\nExpires: {deadline}"])

    def test_changed_receipt_for_an_earlier_failure_is_refused(self):
        self.prior_order("receipt")

    def test_forwarded_history_cannot_replace_the_original_expiry(self):
        later = utc_after(900)
        prior = dict(round=0, history=d._history_digest([]), original_commit=self.original_commit,
                     original_expires_at=utc_after(300))
        with self.assertRaisesRegex(ValueError, "history or original limits changed"):
            d._dispatch_predecessor(self.project, {"expires_at": later},
                dict(intent={}, history=[{}], slot="slot", original_commit=self.original_commit,
                     original_expires_at=later), fields={}, owner=LEAD, pin={},
                row=dict(slot="slot", correction_proof=prior), retry=False, watch=None)

    def test_recovery_after_writer_commit_uses_the_pinned_baseline(self):
        case = self.make_native_case(hints=())
        placement = d._placement(case["placement"])
        before = d.continuation.snapshot(placement)
        self.commit_file("more.txt", "progress")
        self.assertEqual(d.continuation.snapshot(placement, allow_descendant=True)[0], before[0])
        with self.assertRaises(ValueError):
            d.continuation.snapshot(placement)

    def test_retry_after_unsent_can_itself_be_corrected(self):
        self.consecutive_rejections(unsent=True)

    def consecutive_rejections(self, recovery=None, *, unsent=False):
        original_goal = "asma-9866-writer-instructions-01"
        first = "asma-9866-writer-instructions-02"
        second = "asma-9866-writer-instructions-03"
        worker = str(uuid.uuid4())
        route = self.route()
        title = "SWE • SYN-2 • Supervised corrections"
        rejected1 = self.commit_file("rejected1.txt", "first rejected\n")
        failed = self.record_failed_guidance(
            original_goal,
            role="SWE",
            operation="implementation",
            risk="consequential",
            brief=f"{title}\nOriginal implementation.",
            route=route,
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"check": "initial", "revision": rejected1},
        )
        self.native_worker(
            title=title,
            prompt=failed["prepared"]["prompt"],
            terminal="Initial implementation.",
            provider=route["provider"],
            model=route["model"],
            mode=self.mode(route["provider"]),
            effort=route["effort"],
            identity=worker,
        )
        findings1 = "B1 staged workspace entries"
        history1 = [
            {
                "assignment_id": failed["assignment_id"],
                "goal_id": original_goal,
                "evidence": failed["evidence_hash"],
                "rejected_commit": rejected1,
                "findings": findings1,
                "round": 1,
            }
        ]
        assignment1, placement1, intent1 = self.native_bundle_and_intent(
            goal=first,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected1,
            original_commit=self.original_commit,
            findings=findings1,
            title="SWE • SYN-2 • Correct findings",
            history=history1,
        )
        if unsent:
            before = len(self.world.requests())
            with patch.object(d, "_send_ready", side_effect=RuntimeError("interrupted")):
                with self.assertRaisesRegex(RuntimeError, "interrupted"):
                    self.deliver(assignment1, placement1)
            self.assertEqual(len(self.world.requests()), before)
            self.record(first, executor=worker, evidence={"revision": rejected1, "check": "not sent"})
            prior_goal = first
            first = "retry-not-sent"
            assignment1, placement1, intent1 = self.native_bundle_and_intent(
                goal=first, original_goal=original_goal, original_route=route, worker=worker,
                rejected_commit=rejected1, original_commit=self.original_commit,
                findings=findings1, title="SWE • SYN-2 • Correct findings", history=history1,
                message_id=str(uuid.uuid4()), expires_seconds=1600)
        self.assertEqual(self.deliver(assignment1, placement1)["status"], "accepted")
        if unsent:
            prior_attempt = self.state(prior_goal)["attempts"][-1]
            retry = self.state(first)["attempts"][-1]
            self.assertNotEqual(prior_attempt["assignment_id"], retry["assignment_id"])
            self.assertFalse(prior_attempt.get("accepted_id"))
            self.assertTrue(retry["accepted_id"])
            self.assertEqual(self.state(first)["correction_proof"]["failed_assignment_id"],
                             failed["assignment_id"])
        self.assertIn("order", [m["kind"] for m in self.world.agents[worker]["messages"]])
        if recovery and recovery != "park":
            step = self.transport_recovery(worker, first)
            inputs = [row["item"] for row in self.world.agents[worker]["entries"]
                      if row["item"].get("messageId") == step["accepted_id"]]
            self.assertEqual(len(inputs), 1)
            self.assertEqual(inputs[0]["type"], "user_message")
            if recovery == "tampered":
                inputs[0]["text"] += " Changed."
        # Round one correction fails independent review and is recorded failed.
        self.finish(worker, "Fixed B1, ready for re-verification.")
        self.world.write()
        rejected2 = self.commit_file("rejected2.txt", "second rejected\n")
        recorded, evidence_hash = self.record(
            first,
            outcome="failed",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": rejected2, "findings": "B1 still fails"},
        )
        self.assertTrue(recorded["recorded"])
        findings2 = "B1 still fails when staged instructions are nested"
        first_state = self.state(first)
        history2 = [
            dict(history1[0], evidence_path=intent1["evidence_path"]),
            {
                "assignment_id": first_state["attempts"][-1]["assignment_id"],
                "goal_id": first,
                "evidence": evidence_hash,
                "rejected_commit": rejected2,
                "findings": findings2,
                "round": 2,
            },
        ]
        assignment2, placement2, intent2 = self.native_bundle_and_intent(
            goal=second,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected2,
            original_commit=self.original_commit,
            findings=findings2,
            title="SWE • SYN-2 • Correct remaining findings",
            history=history2,
            round_number=2,
            expires_seconds=1200,
            remaining_budget=1200,
            failed_goal_id=first,
            original_expires_at=intent1["original_expires_at"],
        )
        before = set(self.world.agents)
        if recovery == "park":
            self.assertTrue(recorded["escalated"])
            self.assertEqual(recorded["status"], "parked")
            self.assertIn(evidence_hash, recorded["note"])
            replay = d.guidance.record(self.root, self.root / f"{first}.result.json")
            self.assertFalse(replay["escalated"])
            self.assertEqual(recorded["episode"], replay["episode"])
            data = json.loads(placement2.read_text())
            data["correction"].pop("recovery_authorization", None)
            placement2.write_text(json.dumps(data))
            sent = len(self.world.requests())
            for _ in range(2):
                with self.assertRaisesRegex(ValueError, "parked.*changed strategy"):
                    self.deliver(assignment2, placement2)
            self.assertEqual(len(self.world.requests()), sent)
            return
        if recovery == "tampered":
            sent = len(self.world.requests())
            with self.assertRaisesRegex(ValueError, "Unconfirmed worker history proof"):
                self.deliver(assignment2, placement2)
            self.assertEqual(len(self.world.requests()), sent)
            return
        receipt = self.deliver(assignment2, placement2)
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(set(self.world.agents), before)
        second_state = self.state(second)
        self.assertEqual(second_state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(second_state["attempts"][-1]["correction"]["agent_id"], worker)
        self.assertEqual(second_state["correction_intent_id"], intent2["id"])
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]],
            ["ready", "order"] + (["resume"] if recovery else []) + ["ready", "order"],
        )
        self.assertIn("B1 still fails when staged", self.world.agents[worker]["messages"][-1]["text"])
        self.assertEqual(len(self.world.agents), 1)
        # Shortened remaining budget is preserved and cannot be extended.
        third_assignment, third_placement, _ = self.native_bundle_and_intent(
            goal="asma-9866-writer-instructions-04",
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected2,
            original_commit=self.original_commit,
            findings=findings2,
            title="SWE • SYN-2 • Rejected budget",
            history=history2,
            round_number=2,
            expires_seconds=7200,
            remaining_budget=7200,
            failed_goal_id=first,
            original_expires_at=intent1["original_expires_at"],
        )
        with self.assertRaisesRegex(ValueError, "already belongs to another goal"):
            self.deliver(third_assignment, third_placement)
        self.assertEqual(len(self.world.agents), 1)

    def legacy_separate_ticket(self):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("old", "DEV", "implementation", "routine", "DEV • SYN-9 • Earlier work")
        pin = d.guidance.prepare(self.root, route, old)
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
        return route

    def test_manual_replay_witness(self):
        route = self.legacy_separate_ticket()
        job = self.write_assignment("new", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        reply = d.direct_guidance(self.root, route, job, issue=True)
        self.assertTrue(reply["prompt"])
        self.assertFalse(self.world.requests())

    def test_correction_replay_witness(self):
        case = self.make_native_case(hints=())
        self.legacy_separate_ticket()
        before = len(self.world.requests())
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        self.assertEqual(len(self.world.requests()),before+2)
        self.assertEqual(set(self.world.agents),{case["worker"]})

    def test_verified_module_from_separate_catalog(self):
        repo = self.workspace.rename(self.root / "catalog-source")
        self.git_at(repo, "worktree", "add", "-qb", "catalog", str(self.workspace))
        case = self.make_native_case(separate_catalog=True)
        result = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(set(self.world.agents), {case["worker"]})

        self.assert_final_reply(case)

    def assert_final_reply(self, case):
        """A passive page is insufficient. Supply a correlated live SDK completion."""
        worker = case["worker"]
        self.terminal_event(worker, "Corrected and ready for independent verification.")
        self.check_reply(case, worker)

    def terminal_event(self, worker, text):
        self.finish(worker, text)
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        start = "  fetchAgentTimeline:async(id,options)=>{"
        original = sdk.read_text()
        self.assertIn(start, original)
        sdk.write_text(original.replace(start, """  subscribeAgentTimeline(id, callback) {
    this.callback = callback;
    return {subscriptionId:"sub", ready:Promise.resolve(), release:async()=>{}};
  },
  async fetchAgentTimeline(id,options) {
    if (this.callback && !this.requested) {
      this.requested = true;
      const stream = JSON.parse(fs.readFileSync("event.json","utf8"));
      setTimeout(()=>this.callback(stream.event),30);
      return stream.before;
    }
"""))
        seat = self.world.agents[worker]
        before = deepcopy(self.world.page(seat))
        tail = before["entries"].pop()
        turn = tail["turnId"]
        before["window"].update(maxSeq=tail["seqStart"]-1, nextSeq=tail["seqStart"])
        before["agent"].update(status="running", activeTurn=dict(turnId=turn))
        signal = dict(type="agent_stream", payload=dict(
            agentId=worker, subscriptionId="sub", timestamp="2030-01-01T00:00:00.000Z",
            event=dict(type="turn_completed", provider=seat["provider"], turnId=turn,
                       metrics=tail["turnMetrics"])))
        (self.cli / "event.json").write_text(json.dumps(dict(before=before, event=signal)))

    def check_reply(self, case, worker):
        seat = self.world.agents[worker]
        place = d._placement(case["placement"])
        fields = d.guidance._fields(case["assignment"], d.guidance._ASSIGNMENT)
        state = self.state(case["correction_goal"])
        attempt = state["attempts"][-1]
        labels = dict(task=place["task"], role="SWE", orchestration="paseo-direct",
                      operation=case["correction_goal"], fleet=case["route"]["policy_hash"],
                      epic=place["epic"])
        info, rows = d._inspect(place, attempt, labels, case["title"], LEAD)
        live = d.reply.wait(state, attempt, labels, rows[:-1], 8)
        self.assertTrue(live)
        self.assertEqual(live["input"], attempt["accepted_id"])
        proofs = []
        observed = d._supervise(
            self.project, fields, place, state, labels, rows[0]["text"], info, rows, False,
            lambda *_: None, lambda proof, **kw: proofs.append(proof), owner=LEAD,
            terminal=live, observe=True, parent_watched=True,
        )
        self.assertEqual(observed["status"], "reply_observed")
        self.assertEqual([proof["input_id"] for proof in proofs], [attempt["accepted_id"]])
        self.assertEqual([m["kind"] for m in seat["messages"]], ["ready", "order"])

    def test_legacy_reservation_without_baseline_is_held_for_its_owner(self):
        deadline = utc_after(600)
        with self.assertRaisesRegex(ValueError, "placement owner"):
            d._dispatch_predecessor(
                self.project, {"expires_at": deadline},
                {"intent": {}, "history": [{}], "slot": "original",
                 "original_commit": self.original_commit, "original_expires_at": deadline},
                fields={}, owner=LEAD, pin={}, row={"slot": "original",
                    "attempts": [{"placement_expiry": deadline}]}, retry=False, watch=None,
            )
        self.assertFalse(self.world.requests())

    def test_unsent_failed_reservation_releases_only_the_failed_assignment(self):
        self.retry_unsent(False)

    def test_unsent_after_readiness_keeps_idle_worker(self):
        self.retry_unsent(True)

    def test_unsent_after_readiness_keeps_closed_worker(self):
        self.retry_unsent(True, close=True)

    def test_readiness_wrong_sender(self):
        self.retry_unsent(True, change="sender")

    def test_readiness_wrong_text(self):
        self.retry_unsent(True, change="text")

    def retry_unsent(self, ready, close=False, change=None):
        case = self.make_native_case(hints=())
        worker = case["worker"]
        before = len(self.world.requests())
        send = d._send_ready

        def interrupt(*args, **kwargs):
            if ready:
                send(*args, **kwargs)
                self.world.process_requests()
                if close:
                    self.world.close_worker(worker)
                    self.world.write()
            raise RuntimeError("interrupted")

        with patch.object(d, "_send_ready", side_effect=interrupt):
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                self.deliver(case["assignment"], case["placement"])
        self.assertEqual(len(self.world.requests()), before + int(ready))
        self.assertEqual([m["kind"] for m in self.world.agents[worker]["messages"]],
                         ["ready"] if ready else [])
        self.record(case["correction_goal"], executor=worker,
                    evidence={"revision": case["rejected"], "check": "never delivered"})
        assignment, placement, _ = self.native_bundle_and_intent(
            goal="retry-after-unsent", original_goal=case["original_goal"],
            original_route=case["route"], worker=worker, rejected_commit=case["rejected"],
            original_commit=self.original_commit, findings=case["findings"],
            title="SWE • SYN-2 • Correct findings", history=case["history"],
            message_id=str(uuid.uuid4()), expires_seconds=1600)
        if change:
            entries = self.world.agents[worker]["entries"]
            peer = next(row["item"]["agentMessage"] for row in reversed(entries)
                        if "agentMessage" in row["item"])
            if change == "sender":
                peer["sender"]["id"] = str(uuid.uuid4())
            elif change == "answer":
                answer = next(row["item"] for row in reversed(entries)
                              if row["item"].get("text") == "READY")
                answer["text"] = "NOT READY"
            else:
                peer["text"] += " changed"
            self.world.write()
            with self.assertRaisesRegex(ValueError, "Unverified prior readiness"):
                self.deliver(assignment, placement)
            self.assertEqual(len(self.world.requests()), before + 1)
            return
        self.assertEqual(self.deliver(assignment, placement)["status"], "accepted")
        self.assertEqual(set(self.world.agents), {worker})

    def test_linked_success_closes_native_failure_for_later_work(self):
        self.linked_success(False)

    def test_reassessed_linked_success_cannot_close_native_failure(self):
        self.linked_success(True)

    def linked_success(self, reassessed):
        case = self.make_native_case(hints=())
        worker = case["worker"]
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        self.finish(worker, "Fixed the first task.")
        self.world.write()
        fixed = self.commit_file("fixed.txt", "fixed")
        goal = case["correction_goal"]
        self.record(goal, outcome="verified", executor=worker, evidence={"revision": fixed})
        if reassessed:
            self.reassess(goal)
        rejected = self.commit_file("later.txt", "later work")
        later = self.record_failed_guidance(
            "later-order", role="SWE", operation="implementation", risk="consequential",
            brief="SWE • SYN-2 • Later work", route=case["route"], executor=worker,
            verifier=str(uuid.uuid4()), evidence={"revision": rejected, "baseline": fixed})
        agent = self.world.agents[worker]
        self.world.add_entry(agent, self.world.peer(
            LEAD, later["prepared"]["prompt"], str(uuid.uuid4())), "later")
        self.world.add_entry(agent, dict(type="assistant_message", text="Submitted."), "later")
        self.world.close_worker(worker)
        history = [dict(assignment_id=later["assignment_id"], goal_id="later-order",
                        evidence=later["evidence_hash"], rejected_commit=rejected, round=1)]
        assignment, placement, _ = self.native_bundle_and_intent(
            goal="later-correction", original_goal="later-order", original_route=case["route"],
            worker=worker, rejected_commit=rejected, original_commit=fixed, findings="Later issue",
            title="SWE • SYN-2 • Correct later work", history=history)
        before = len(self.world.requests())
        if reassessed:
            with self.assertRaisesRegex(ValueError, "earlier failed"):
                self.deliver(assignment, placement)
            self.assertEqual(len(self.world.requests()), before)
        else:
            self.assertEqual(self.deliver(assignment, placement)["status"], "accepted")

    def test_prior_failed_native_order_cannot_be_omitted(self):
        self.prior_order("failed")

    def test_current_reassessment_can_be_corrected(self):
        case = self.make_native_case(reassess=True)
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")

    def test_changed_baseline_follows_previous_rejection(self):
        self.prior_order("descendant")

    def test_changed_baseline_without_continuity_is_held(self):
        self.prior_order("unlinked")

    def test_risk_change_preserves_complete_history(self):
        self.prior_order("complete-other")

    def test_risk_change_cannot_extend_earlier_deadline(self):
        self.prior_order("deadline-other")

    def test_unknown_task_relationship_is_held(self):
        self.prior_order("unproven")

    def test_different_scope_cannot_remove_a_failure(self):
        self.prior_order("other")

    def test_prior_native_unsettled(self):
        self.prior_order("missing")

    def test_prior_native_intervention(self):
        self.prior_order("intervention")

    def test_prior_native_inconclusive(self):
        self.prior_order("inconclusive")

    def test_prior_native_reassessment(self):
        self.prior_order("reassessed")

    def test_complete_native_history_can_continue(self):
        self.prior_order("complete")

    def test_ordinary_history_cannot_restart_as_round_one(self):
        self.ordinary_reuse("failed")

    def test_native_configured_restart(self):
        self.native_restart("Resume working.", True)

    def test_native_unverified_restart(self):
        self.native_restart("Resume working. New task.", False)

    def native_restart(self, text, valid):
        case = self.make_native_case(hints=())
        worker = case["worker"]
        seat = self.world.agents[worker]
        self.world.add_entry(seat, dict(type="user_message", messageId=str(uuid.uuid4()), text=text),
                             "restart")
        self.world.add_entry(seat, dict(type="assistant_message", text="Finished"), "restart")
        self.world.close_worker(worker)
        with patch.object(d.continuation, "resume_prompt", return_value="Resume working."):
            if valid:
                self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
            else:
                with self.assertRaisesRegex(ValueError, "unverified input|history proof"):
                    self.deliver(case["assignment"], case["placement"])
                self.assertFalse(self.world.requests())

    signature = ""

    def test_native_earlier_owner_hint(self):
        self.prior_order("complete", hint=True)

    def test_native_earlier_signed_hint(self):
        self.signature = "LSA • SYN-1 • Lead topic\n"
        self.prior_order("complete", hint=True)

    def test_proven_limit_notice(self):
        self.ordinary_reuse("zero")

    def test_limit_notice_stored_before_quota_event(self):
        self.ordinary_reuse("zero-before")

    def test_unproven_limit_notice(self):
        self.ordinary_reuse("fake-zero")

    def test_repeated_dispatched_brief(self):
        self.ordinary_reuse("repeat")

    def test_owner_hint_before_result(self):
        self.ordinary_reuse("hint")

    def test_signed_hint_before_result(self):
        self.signature = "LSA • SYN-1 • Lead topic\n"
        self.ordinary_reuse("hint")

    def test_signed_hint_of_another_chat(self):
        self.signature = "LSA • SYN-1 • Lead topic\n"
        self.ordinary_reuse("foreign")

    def test_archived_direct_failure(self):
        self.ordinary_reuse("archived")

    def test_archived_direct_other_writer_role(self):
        self.ordinary_reuse("prior-role")

    def test_archived_direct_missing_label(self):
        self.ordinary_reuse("prior-label")

    def test_archived_direct_other_workspace(self):
        self.ordinary_reuse("prior-workspace")

    def test_pending_missing_role(self):
        self.ordinary_reuse("pending-hidden")

    def test_pending_moved_worker(self):
        self.ordinary_reuse("pending-moved")

    def test_unsettled_same_ticket_is_never_separate(self):
        title = "DEV • SYN-2 • Previous"
        prior = self.write_assignment("prior", "DEV", "implementation", "routine", title)
        prepared = d.guidance.prepare(self.root, self.route(lead.BINDING_BUILD), prior)
        with d.guidance._history(self.project) as db:
            prompt = prepared["prompt"]
            with self.assertRaisesRegex(ValueError, "unsettled"):
                d._pinned_order(db, prompt, separate_from="SYN-2")
            self.assertTrue(d._pinned_order(db, prompt, separate_from="SYN-9"))
            db.execute("DELETE FROM pin_work")
            with self.assertRaisesRegex(ValueError, "unsettled"):
                d._pinned_order(db, prompt, separate_from="SYN-9")

    def test_comment_edit_does_not_replace_the_original_policy_pin(self):
        case = self.make_native_case(hints=())
        with (self.config / "fleet.yml").open("a") as out:
            out.write("# comment only\n")
        path = case["placement"]
        placement = json.loads(path.read_text())
        placement["correction"]["policy_hash"] = self.route()["policy_hash"]
        path.write_text(json.dumps(placement))
        count = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "original policy_hash"):
            self.deliver(case["assignment"], path)
        self.assertEqual(len(self.world.requests()), count)

    def test_original_settings_prove_only_the_predecessor(self):
        case = self.make_native_case(hints=())
        prior = d.guidance._config(self.root, include_settings=True)[1]
        (self.config / "tooling.yml").write_text(TOOLING + "\nguidance: {minimum: structured}\n")
        path = case["placement"]
        data = json.loads(path.read_text())
        data["correction"]["original_settings"] = {"minimum": "invented"}
        path.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "original guidance scope"):
            self.deliver(case["assignment"], path)
        data["correction"]["original_settings"] = prior
        path.write_text(json.dumps(data))
        self.assertEqual(self.deliver(case["assignment"], path)["status"], "accepted")

    def test_original_route_accepts_comment_only_edit(self):
        case = self.make_native_case(hints=())
        with (self.config / "fleet.yml").open("a") as out:
            out.write("# comment only\n")
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")

    def test_policy_edit_cannot_modify_the_original_route(self):
        case = self.make_native_case(hints=())
        with (self.config / "fleet.yml").open("a") as out:
            out.write("extra: changed\n")
        count = len(self.world.requests())
        with self.assertRaises(ValueError):
            self.deliver(case["assignment"], case["placement"])
        self.assertEqual(len(self.world.requests()), count)

    def test_writer_watch_requires_grant_and_original_parent(self):
        watch = dict(grant=GRANT, parent=LEAD, parent_proof="proof")
        self.assertTrue(d._writer_watch(watch, LEAD))
        self.assertFalse(d._writer_watch(watch, "another-lead"))
        for key in watch:
            with self.subTest(missing=key):
                self.assertFalse(d._writer_watch({k: v for k, v in watch.items() if k != key}, LEAD))

    def test_pre_assignment_readiness_is_exact_and_never_an_order(self):
        title = "SWE • SYN-2 • Writer work\n"
        ack = (title + "Placement and handoff readiness only. Reply ACK " + "a" * 40 +
               " for the independent read-only handoff at this revision. No tools or work until the initial assignment.")
        fresh = (title + "Readiness only for fresh independent verification. Confirm both exact "
                 "SHA and tree pairs, role and independence, no outstanding activity. No tool use, "
                 "no testing, no task effects yet. Reply READY with both pairs or report a conflict.")
        pair = (title + "Readiness only for fresh independent SYN-2 verification. Confirm both exact "
                "SHA and tree pairs, role and independence, no outstanding activity. ")
        short = pair + "No tool use, no testing, no task effects yet."
        long = (pair + "org/worker dispatcher " + "a"*40 + " tree " + "b"*40 +
                " and org/check checker " + "c"*40 + " tree " + "d"*40 +
                ". Prior rejections and holds remain. No tool use, no testing, no task effects yet. "
                "Reply READY with both pairs or report a conflict. Await the separately verified order from this parent.")
        for changed in (long.replace("a"*40, "a"*39), long.replace("SYN-2 verification", "SYN-3 verification"),
                        long.replace("org/check", "start work"), short.replace("No tool use", "Use tools")):
            self.assertFalse(d._readiness_text(changed, legacy=True))
        for probe in (short, long, ack, ack.replace("read-only handoff", "read-only checker handoff"), fresh,
                      title + "Readiness only for your next assignment. No tools or task effects yet. Reply READY.",
                      "Placement check only. No tools or task effects. Reply READY and end this turn."):
            with self.subTest(probe=probe):
                self.assertTrue(d._readiness_text(probe, legacy=True))
                self.assertFalse(d._readiness_text(probe))
                self.assertFalse(d._readiness_text(probe + "\nStart work.", legacy=True))
        self.assertFalse(d._readiness_text(ack.replace("a" * 40, "a" * 39), legacy=True))
        self.assertFalse(d._readiness_text("Title\nPlacement check only. Reply READY and stop.", legacy=True))

    def test_titled_hint_is_limited_to_the_active_order(self):
        title = "SWE • SYN-2 • Writer"
        self.assertTrue(d._hint_text(title + "\nHint only: use the fixture", title))
        self.assertFalse(d._hint_text("QA • SYN-2 • Writer\nHint only: use the fixture", title))
        self.assertFalse(d._hint_text(title + "\nStart a new assignment", title))
        self.assertFalse(d._hint_text(title + "\nHint only: use it\nDEV • SYN-2 • New", title))

    def test_a_lead_may_sign_its_hint_with_its_own_title(self):
        title = "SWE • SYN-2 • Writer"
        signed = "LSA • SYN-1 • Lead topic\n"
        self.assertTrue(d._hint_text(signed + "Hint for your open assignment.\nSame scope.", title))
        for text, order in (
            (signed + title + "\nStart a new assignment", title),  # A forwarded order stays unknown.
            (signed + "\n" + title + "\nStart a new assignment", title),
            (signed, title),
            (title.replace("Writer", "Other") + "\nHint for your open assignment.", title),
            (signed + "Continue.", "LSA • SYN-1 • Order for a lead"),
            (signed + "Continue.", None),
        ):
            with self.subTest(text=text, order=order):
                self.assertFalse(d._hint_text(text, order))

    def test_legacy_pin_without_a_slot_does_not_stop_first_order(self):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("old", "DEV", "implementation", "routine",
                                    "DEV • SYN-9 • Earlier work")
        pin = d.guidance.prepare(self.root, route, old)
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
        job = self.write_assignment("new", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        place = self.write_placement("new", commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        result = self.deliver(job, place, binding=lead.BINDING_BUILD)
        self.assertEqual(result["status"], "accepted")
        self.assertIn(pin["assignment_id"], d.guidance._inventory(self.root)["unclassified"])

    def test_issued_manual_prompt_is_not_an_unsent_preview(self):
        job = self.write_assignment("manual", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        route = self.route(lead.BINDING_BUILD)
        pin = d.direct_guidance(self.root, route, job, issue=True)
        self.assertIn("prompt", pin)
        self.assertNotIn("prompt", d.direct_guidance(self.root, route, job))
        place = self.write_placement("manual", commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        with self.assertRaisesRegex(d.DispatchError, "explicit correction"):
            self.deliver(job, place, binding=lead.BINDING_BUILD)
        self.assertFalse(self.world.requests())
        self.assertFalse(self.world.agents)

    def test_unclassified_same_brief_still_requires_reconciliation(self):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("old", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        d.guidance.prepare(self.root, route, old)
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM pin_work")
        job = self.write_assignment("new", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        place = self.write_placement("new", commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        with self.assertRaisesRegex(d.DispatchError, "explicit correction"):
            self.deliver(job, place, binding=lead.BINDING_BUILD)
        self.assertFalse(self.world.requests())

    def test_unsent_recovery_withdraws_despite_concurrent_unknown_order(self):
        self.concurrent_order(legacy=True)

    def test_recovery_continues_beside_identified_reader(self):
        self.concurrent_order(legacy=False)

    def test_manual_role_must_match_the_selected_binding(self):
        route = self.route(lead.BINDING_BUILD)
        with d.guidance._history(self.project):
            pass
        for role in ("QA", "LSA", "REVIEWER", "REV-B"):
            job = self.write_assignment("wrong-role", role, "build", "routine", "Fix the parser")
            with self.subTest(role=role), self.assertRaisesRegex(ValueError, "binding"):
                d.direct_guidance(self.root, route, job, issue=True)
        with d.guidance._history(self.project) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM pins").fetchone()[0], 0)
        for role in ("REVIEWER", "REV-B"):
            (self.config / "tooling.yml").write_text(TOOLING.replace("check: QA", "check: " + role))
            job = self.write_assignment("short-"+role, role, "verification", "routine", "Review")
            pin = d.direct_guidance(self.root, self.route(lead.BINDING_CHECK), job, issue=True)
            with d.guidance._history(self.project) as db:
                self.assertNotIn(pin["assignment_id"], d._unresolved_work(db, "DEV", "SYN-2", None, set()))

    def test_supervised_separation_requires_observed_reply_and_verification(self):
        self.review_manual()

    def test_visible_manual_failure_is_separate_after_review(self):
        self.review_manual(outcome="failed")

    def test_visible_manual_success_is_separate_after_review(self):
        self.review_manual(outcome="verified")

    def test_reviewed_origin_protects_only_the_proven_ticket(self):
        self.review_manual(origin=True)

    def test_audit_refuses_unknown_exclusion_before_placement(self):
        self.review_manual(invalid="vendor")

    def test_audit_refuses_missing_supervision_before_placement(self):
        self.review_manual(invalid="supervision")

    def test_audit_refuses_unproven_watcher_before_placement(self):
        with patch.object(d, "_writer_watch", return_value=False):
            self.review_manual(invalid="watch")

    def test_audit_refuses_wrong_operation_before_placement(self):
        self.review_manual(invalid="operation")

    def test_recovery_holds_after_reviewed_original_changes(self):
        self.review_manual(recover="changed")

    def test_recovery_preserves_valid_review(self):
        self.review_manual(recover="valid")

    def review_manual(self, *, outcome=None, origin=False, invalid=None, recover=None):
        (self.config / "tooling.yml").write_text(TOOLING.replace("check: QA", "check: AUD"))
        goal, brief = "legacy", "DEV • Reformat documentation"
        scope = d.guidance._scope(self.root, self.route(lead.BINDING_BUILD),
                                  dict(role="DEV", operation="build", risk="routine"))
        h = d.guidance._hash
        identity = h([h(scope), goal])
        prompt = brief + "\n\nOriginal guidance"
        with d.guidance._history(self.project) as db:
            db.execute("INSERT INTO pins VALUES (?,?,?,?,?,?,?,?)",
                       (identity, h(scope), goal, h(brief), 0, "c"*64, "guided", d._sha(prompt)))
        basis = "Manual notes belong to " + ("SYN-2" if origin else "SYN-9")
        proposal = dict(kind="propose-separation-v1", scope=scope, assignment_id=identity,
                        goal_id=goal, brief=brief, prompt=prompt, separate_from="SYN-2",
                        owner=LEAD, basis_sha256=d._sha(basis))
        if outcome:
            self.record(goal, executor="builder", assignment_id=identity, outcome=outcome)
        if origin:
            proposal.pop("separate_from")
            proposal.update(kind="propose-origin-v1", original_ticket="SYN-2")
        path = self.root / "proposal.json"
        path.write_text(json.dumps(proposal))
        path.chmod(0o600)
        marker = d.guidance.record(self.root, path)["review_response"]
        ticket = "SYN-2"
        audit = self.write_assignment("audit", "AUD", "build" if invalid == "operation" else "evidence-audit", "routine",
                                      f"AUD • {ticket} • Review legacy separation\n" + marker +
                                      f"\nContributor vendor: red\nEvidence: {basis}"
                                      "\nCheck the evidence. Return only line two if confirmed.")
        place = self.write_placement("audit", task=ticket, commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        def run():
            return self.deliver(audit, place, binding=lead.BINDING_CHECK, supervise=invalid != "supervision",
                                excluded=("invented",) if invalid == "vendor" else ("red",))
        if invalid:
            reason = {
                "operation": "supervised independent separation audit",
                "watch": "supervised independent separation audit",
                "vendor": "Exclude the original contributor vendor",
                "supervision": "dispatch with supervision",
            }[invalid]
            with self.assertRaisesRegex(ValueError, reason):
                run()
            self.assertFalse(self.world.requests())
            self.assertFalse(self.world.agents)
            return
        self.assertEqual(run()["status"], "history_unconfirmed")
        self.world.process_requests()
        wait = d.reply.wait
        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            self.terminal_event(attempt["agent_id"], marker)
            return wait(state, attempt, labels, rows, 8)
        with patch.object(d.reply, "wait", side_effect=complete):
            self.assertEqual(run()["status"], "reply_observed")
        state = self.state("audit")
        attempt = state["attempts"][-1]
        request = dict(proposal, kind="confirm-origin-v1" if origin else "separate-work-v1",
                       review_assignment_id=attempt["assignment_id"])
        path.write_text(json.dumps(request))
        with self.assertRaises(ValueError):
            d.guidance.record(self.root, path)
        with self.assertRaisesRegex(ValueError, "independent"):
            self.record("audit", outcome="verified", executor=attempt["agent_id"], verifier=LEAD,
                        evidence=dict(separation_review=state["separation_review"],
                                      return_readback_sha256=state["reply_proof"]["return_readback_sha256"]))
        self.record("audit", outcome="verified", executor=attempt["agent_id"],
                    evidence=dict(separation_review=state["separation_review"],
                                  return_readback_sha256=state["reply_proof"]["return_readback_sha256"]))
        effect = "classified" if origin else "separated"
        self.assertTrue(d.guidance.record(self.root, path)[effect])
        self.assertFalse(d.guidance.record(self.root, path)[effect])
        with d.guidance._history(self.project) as db:
            if origin:
                self.assertIn(identity, d._unresolved_work(db, "DEV", "SYN-2", None, set()))
                for other in ("SYN-3", "SYN-9"):
                    self.assertNotIn(identity, d._unresolved_work(db, "SWE", other, None, set()))
                    self.assertTrue(d._pinned_order(db, prompt, separate_from=other))
                with self.assertRaises(d.DispatchError):
                    d._pinned_order(db, prompt, separate_from="SYN-2")
                return
            self.assertTrue(d.guidance.separated(db, identity, d._sha(prompt), "SYN-2"))
            self.assertFalse(d.guidance.separated(db, identity, d._sha(prompt), "SYN-9"))
            self.assertEqual(d.guidance.separated(db, identity, d._sha(prompt), "SYN-3"), origin)
            self.assertTrue(d._pinned_order(db, prompt, separate_from="SYN-2"))
            if not outcome:
                self.assertIn(identity, d._unresolved_work(db, "SWE", "SYN-9", None, set()))
                with self.assertRaises(d.DispatchError):
                    d._pinned_order(db, prompt, separate_from="SYN-9")
        earlier = self.native_worker(title="DEV • SYN-9 • Earlier", task="SYN-9", prompt=prompt, terminal="Done")
        self.world.agents[earlier]["labels"]["role"] = "DEV"
        self.world.write()
        case = self.make_native_case(hints=())
        before = len(self.world.requests())
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        self.assertEqual(len(self.world.requests()), before + 2)
        if recover:
            self.world.process_requests()
            count = len(self.world.requests())
            if recover == "changed":
                self.record(goal, executor="builder", assignment_id=identity)
            self.transport_recovery(case["worker"], case["correction_goal"],
                                    other_agents=2, held=recover == "changed")
            self.assertEqual(len(self.world.requests()), count + (recover == "valid"))
            return
        if not outcome:
            self.record(goal, executor="builder", assignment_id=identity)
            with d.guidance._history(self.project) as db:
                self.assertFalse(d.guidance.separated(db, identity, d._sha(prompt), "SYN-2"))
                self.assertIn(identity, d._unresolved_work(db, "SWE", "SYN-2", None, set()))

    def test_same_slot_reader_requires_exact_pre_upgrade_proof(self):
        goal = "old-qa"
        brief = "QA • SYN-2 • Check the change"
        job = self.write_assignment(goal, "QA", "verification", "routine", brief)
        place = self.write_placement(goal, commit=self.original_commit, bundle=None, digest=None)
        route = self.route(lead.BINDING_CHECK)
        pin = d.guidance.prepare(self.root, route, job)
        self.assertEqual(self.deliver(job, place, binding=lead.BINDING_CHECK, excluded=("red",))["status"], "accepted")
        self.world.process_requests()
        state = self.state(goal)
        attempt = state["attempts"][-1]
        reader = attempt["agent_id"]
        self.finish(reader, "Review complete")
        self.record(goal, executor=reader, outcome="verified")
        self.world.close_worker(reader)
        self.world.write()
        attempt.pop("work_key")
        with d.guidance._history(self.project) as db:
            db.execute("UPDATE dispatch SET body=? WHERE goal=?", (json.dumps(state), goal))
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
        case = self.make_native_case(hints=())
        with self.assertRaisesRegex(ValueError, "Missing dispatched worker history proof"):
            self.deliver(case["assignment"], case["placement"])
        scope = d.guidance._scope(self.root, route, dict(role="QA", operation="verification", risk="routine"))
        proof = self.root / "recover.json"
        proof.write_text(json.dumps(dict(kind="recover-work-v1", scope=scope, goal_id=goal,
                                         assignment_id=pin["assignment_id"], prompt=pin["prompt"], brief=brief)))
        proof.chmod(0o600)
        self.assertTrue(d.guidance.record(self.root, proof)["recovered"])
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        self.assertEqual(self.state(goal), state)

    def test_recovery_continues_beside_short_reader_title(self):
        self.concurrent_order(legacy=False, title="QA • Check the work")

    def concurrent_order(self, *, legacy, title="Unlabelled review"):
        goal = "first-01"
        job = self.write_assignment(goal, "SWE", "implementation", "routine",
                                    "SWE • SYN-2 • Build the change\nCommit one change.")
        place = self.write_placement(goal, commit=self.original_commit, bundle=None,
                                     digest=None, expires=utc_after(3300))
        self.assertEqual(self.deliver(job, place)["status"], "accepted")
        self.world.process_requests()
        worker = self.state(goal)["attempts"][-1]["agent_id"]
        self.world.fail_turn(worker, "[System Error] Connection reset by peer\n\ncode: unknown")
        before = len(self.world.requests())
        review = self.write_assignment("reader", "QA", "verification", "routine", title)
        route = self.route(lead.BINDING_CHECK)
        original = d._release_guarded
        injected = []

        def guard(project, current, state, authorize):
            if current == goal and state["phase"] == "resuming" and not injected:
                injected.append(d.direct_guidance(self.root, route, review)["assignment_id"])
                if not legacy:
                    return original(project, current, state, authorize)
                # Simulate an older client with no bound role or ticket.
                with d.guidance._history(self.project) as db:
                    db.execute("DELETE FROM pin_work WHERE assignment_id=?", (injected[0],))
            return original(project, current, state, authorize)

        with patch.object(d, "_release_guarded", side_effect=guard), patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            for _ in range(2):
                d.supervision.sweep(self.root, lambda *_: None, lambda *_: GRANT, watch_grant=lambda *_: GRANT)
                state = self.state(goal)
                self.assertTrue(injected)
                if not legacy:
                    self.assertEqual(len(self.world.requests()), before + 1)
                    self.assertEqual(state["phase"], "accepted")
                    self.assertTrue(state["recovery"]["attempts"][-1]["accepted_id"])
                    return
                self.assertEqual(len(self.world.requests()), before)
                self.assertEqual(state["phase"], "accepted")
                self.assertFalse(state["recovery"]["attempts"])

    def test_unindexed_unsettled_same_work_blocks_a_new_goal(self):
        self.legacy_admission("SYN-2", "pending")

    def test_unindexed_reassessed_work_blocks_a_new_goal(self):
        self.legacy_admission("SYN-2", "reassessed")

    def test_unindexed_missing_order_holds_for_owner(self):
        self.legacy_admission("SYN-9", "missing")

    def test_changed_order_cannot_supply_a_different_ticket(self):
        self.legacy_admission("SYN-2", "changed")

    def test_unindexed_separate_order_survives_verified_reuse(self):
        self.legacy_admission("SYN-9", "separate")

    def legacy_admission(self, ticket, scenario):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("old", "DEV", "implementation", "routine",
                                    f"DEV • {ticket} • Earlier work")
        pin = d.guidance.prepare(self.root, route, old)
        if scenario != "pending":
            self.record("old", assignment_id=pin["assignment_id"],
                        outcome="verified" if scenario == "reassessed" else "failed",
                        evidence={"revision": self.original_commit})
        if scenario == "reassessed":
            self.reassess("old")
        if scenario == "missing":
            old.unlink()
        if scenario == "changed":
            old.write_text(old.read_text().replace("SYN-2", "SYN-9"))
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
        for goal in ("new", "later"):
            job = self.write_assignment(goal, "DEV", "implementation", "routine", lead.BUILD_BRIEF)
            revision = self.world.git("rev-parse", "HEAD")
            place = self.write_placement(goal, commit=revision, bundle=None, digest=None, expires=utc_after(3300))
            if scenario != "separate":
                with self.assertRaisesRegex(d.DispatchError, "explicit correction"):
                    self.deliver(job, place, binding=lead.BINDING_BUILD)
                self.assertFalse(self.world.requests())
                return
            self.assertEqual(self.deliver(job, place, binding=lead.BINDING_BUILD)["status"], "accepted")
            worker = self.state(goal)["attempts"][-1]["agent_id"]
            self.finish(worker, "Completed.")
            self.record(goal, executor=worker, outcome="verified", evidence={"revision": revision, "goal": goal})
        self.assertEqual(len(self.world.agents), 1)
        self.assertIn(pin["assignment_id"], d.guidance._inventory(self.root)["unclassified"])

    def test_first_writer_preview_leaves_no_order(self):
        job = self.write_assignment("preview", "DEV", "implementation", "routine", lead.BUILD_BRIEF)
        route = self.route(lead.BINDING_BUILD)
        preview = d.direct_guidance(self.root, route, job)
        self.assertTrue(preview.get("dispatch_required"))
        self.assertFalse({"prompt", "assignment_id"} & preview.keys())
        with d.guidance._history(self.project) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM pins").fetchone()[0], 0)
        placement = self.write_placement("preview", commit=self.original_commit, bundle=None,
                                         digest=None, expires=utc_after(3300))
        self.assertEqual(self.deliver(job, placement, binding=lead.BINDING_BUILD)["status"], "accepted")

    def test_preview_does_not_consume_correction_goal(self):
        case = self.make_native_case(hints=())
        preview = d.direct_guidance(self.root, case["route"], case["assignment"])
        self.assertTrue(preview["dispatch_required"])
        self.assertNotIn("prompt", preview)
        result = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(result["status"], "accepted")

    def test_pending_other_task(self):
        self.ordinary_reuse("other-pending")

    def test_pending_identical_goal_different_policy(self):
        self.ordinary_reuse("pending-collision")

    def test_pending_other_ticket_visible(self):
        self.ordinary_reuse("other-visible")

    def test_visible_legacy_task_with_matching_pinned_scope(self):
        self.ordinary_reuse("other-legacy")

    def test_legacy_recovered_other_task(self):
        self.ordinary_reuse("other-restored")

    def test_closed_prior_workspace(self):
        self.separate_after_verified(moved=True)

    def test_closed_prior_same_workspace(self):
        self.separate_after_verified(moved=False)

    def test_reassessed_prior_workspace(self):
        self.separate_after_verified(moved=True, reverse=True)

    def separate_after_verified(self, *, moved, reverse=False):
        first = self.make_native_case(hints=(), original_goal="first-build", correction_goal="first-repair")
        self.assertEqual(self.deliver(first["assignment"], first["placement"])["status"], "accepted")
        self.finish(first["worker"], "Completed correction.")
        self.world.write()
        fixed = self.commit_file("fixed.txt", "fixed")
        self.record("first-repair", executor=first["worker"], outcome="verified", evidence={"revision": fixed})
        if reverse:
            self.reassess("first-repair")
        self.world.archive_worker(first["worker"])
        self.original_commit = fixed
        later = self.make_native_case(hints=(), original_goal="later-build", correction_goal="later-repair",
                                     rejected_name="second.txt", rejected_text="new work")
        self.assertNotEqual(first["worker"], later["worker"])
        if moved:
            inspect = self.world.paseo

            def workspace(args):
                response = inspect(args)
                if args[:2] == ["workspace", "ls"]:
                    spaces = json.loads(response.stdout)
                    spaces[0]["workspaceId"] = "w2"
                    response.stdout = json.dumps(spaces)
                return response

            self.enterContext(patch.object(self.world, "paseo", side_effect=workspace))
            self.world.agents[later["worker"]]["workspaceId"] = "w2"
            data = json.loads(later["placement"].read_text())
            data["workspace_id"] = "w2"
            data["correction"]["slot"] = d.guidance._hash(["p", "w2"])
            later["placement"].write_text(json.dumps(data))
        self.world.write()
        before = len(self.world.requests())
        if reverse:
            with self.assertRaisesRegex(ValueError, "history proof"):
                self.deliver(later["assignment"], later["placement"])
            self.assertEqual(len(self.world.requests()), before)
        else:
            result = self.deliver(later["assignment"], later["placement"])
            self.assertEqual(result["status"], "accepted")
            self.assertEqual(len(self.world.requests()), before + 2)

    def test_continuity_missing_role(self):
        self.ordinary_reuse("missing-role")

    def test_continuity_reader_label(self):
        self.ordinary_reuse("reader-label")

    def test_continuity_moved_anonymous(self):
        self.ordinary_reuse("moved-anonymous")

    def test_continuity_moved_verified(self):
        self.ordinary_reuse("moved-verified")

    def test_continuity_moved_reassessed(self):
        self.ordinary_reuse("moved-reassessed")

    def test_continuity_changed_role_verified(self):
        self.ordinary_reuse("changed-role-verified")

    def test_continuity_other_hint(self):
        self.ordinary_reuse("other-hint")

    def test_continuity_other_restart(self):
        self.ordinary_reuse("other-restart")

    def test_continuity_other_lead(self):
        self.ordinary_reuse("other-lead")

    def test_continuity_other_unknown(self):
        self.ordinary_reuse("other-unknown")

    def test_continuity_other_failed(self):
        self.ordinary_reuse("other-failed")

    def test_continuity_legacy_moved(self):
        self.ordinary_reuse("legacy-moved")

    def test_archived_direct_success(self):
        self.ordinary_reuse("archived-success")

    def test_unknown_hint_sender(self):
        self.ordinary_reuse("foreign")

    def test_duplicate_delivery_refused(self):
        self.ordinary_reuse("duplicate")

    def test_configured_restart_during_work(self):
        self.ordinary_reuse("restart")

    def test_unknown_input_refused(self):
        self.ordinary_reuse("unknown")

    def test_changed_order_refused(self):
        self.ordinary_reuse("changed")

    def test_ordinary_reuse_after_verified_work(self):
        self.ordinary_reuse("verified")

    def test_ordinary_reuse_after_reassessed_work(self):
        self.ordinary_reuse("reassessed")

    def test_late_reassessment_blocks_second_explicit_round(self):
        self.ordinary_reuse("late")

    def test_no_deadline_extension_in_second_round(self):
        self.ordinary_reuse("extend")

    def test_unindexed_other_title_needs_the_original_scope(self):
        self.ordinary_reuse("other-unproven")

    def test_clean_second_explicit_round(self):
        self.ordinary_reuse("control")

    def test_after_ready_reassessment_blocks_order(self):
        self.ordinary_reuse("during")

    def test_final_reassessment_blocks_order(self):
        self.ordinary_reuse("subscribe")

    def test_superseded_failed_job_on_same_revision(self):
        self.ordinary_reuse("superseded")

    def test_replaced_worker_does_not_reset_failures(self):
        self.ordinary_reuse("replacement")

    def test_interleaved_direct_failure_blocks_round_one(self):
        self.ordinary_reuse("interleaved")

    def test_later_direct_order_supersedes_dispatched_job(self):
        self.ordinary_reuse("direct-later")

    def test_unrelated_ticket_can_be_separated(self):
        self.prior_order("unrelated")

    def reassess(self, goal):
        original = self.root / f"{goal}.evidence.json"
        fields = json.loads(original.read_text())
        fields.update(outcome="failed", original_evidence_hash=sha_file(original))
        fields.pop("evidence")
        revised = self.root / "later.json"
        revised.write_text(json.dumps(dict(fields, evidence={"check": "later failure"})))
        request = self.root / "later-result.json"
        request.write_text(json.dumps(dict(fields, original_evidence_path=str(original),
                                           evidence_path=str(revised))))
        d.guidance.record(self.root, request)

    def test_consequential_dev_followup_requires_settlement(self):
        self.ordinary_reuse("failed", risk="consequential", later=600)

    def test_verified_consequential_dev_can_start_separate_work(self):
        self.ordinary_reuse("verified", risk="consequential", later=600)

    def test_routine_dev_cannot_extend_failed_work(self):
        self.ordinary_reuse("failed", later=1200)

    def ordinary_reuse(self, outcome, *, risk="routine", later=0):
        binding = lead.BINDING_BUILD
        route = self.route(binding)
        deadline = utc_after(4100 if outcome == "replacement" else 5200)
        first_expiry = datetime.fromisoformat(deadline)
        revision = self.original_commit
        findings = "Expected 42"
        historical = outcome in ("archived", "archived-success", "prior-role", "prior-label", "prior-workspace")
        historical = historical or outcome in (
            "missing-role", "reader-label", "moved-anonymous", "moved-verified", "moved-reassessed",
            "changed-role-verified", "other-hint", "other-restart", "other-lead", "other-unknown",
            "other-failed", "other-legacy", "other-unproven", "legacy-moved",
        )
        historical = historical or outcome in ("pending-hidden", "pending-moved", "other-pending", "other-restored", "other-visible", "pending-collision")
        if historical:
            previous = str(uuid.uuid4())
            prior_role = "SWE" if outcome in ("prior-role", "changed-role-verified") else "DEV"
            ticket = "SYN-9" if outcome.startswith("other-") else "SYN-2"
            verified = outcome in ("archived-success", "changed-role-verified", "moved-verified",
                                   "moved-reassessed", "other-hint", "other-restart", "other-lead",
                                   "other-unknown")
            brief = f"{prior_role} • {ticket} • Previous job\nBaseline: {revision}\nExpires: {utc_after(299)}"
            goal = "explicit-03" if outcome == "pending-collision" else "prior-direct"
            prior = self.write_assignment(goal, prior_role, "implementation", "routine", brief)
            previous_route = dict(route, policy_hash="e"*64) if outcome in ("pending-collision", "other-unproven") else route
            prepared = d.guidance.prepare(self.root, previous_route, prior)
            self.record(goal, executor=previous, assignment_id=prepared["assignment_id"],
                        outcome="verified" if verified else "failed",
                        evidence={"revision": revision})
            self.native_worker(title=f"{prior_role} • {ticket} • Previous job", identity=previous, task=ticket,
                               prompt=prepared["prompt"], terminal="Submitted")
            prior_seat = self.world.agents[previous]
            prior_seat["labels"]["role"] = prior_role
            if outcome == "prior-workspace":
                prior_seat["workspaceId"] = "old-workspace"
            if outcome == "prior-label":
                del prior_seat["labels"]["task"]
            if outcome in ("pending-hidden", "pending-moved", "other-pending", "other-restored", "other-visible", "pending-collision"):
                with d.guidance._history(d.guidance._config(self.root)[0]) as db:
                    if outcome == "other-restored":
                        db.execute("DELETE FROM pin_work WHERE assignment_id=?", (prepared["assignment_id"],))
                    else:
                        db.execute("DELETE FROM results WHERE assignment_id=?", (prepared["assignment_id"],))
                if outcome == "other-visible":
                    pass
                elif outcome != "pending-hidden":
                    prior_seat["workspaceId"] = "w0"
                else:
                    prior_seat["labels"]["role"] = "QA"
                if outcome == "other-restored":
                    recovery = self.root / "scope-recovery.json"
                    project, settings = d.guidance._config(self.root, include_settings=True)
                    scope = {key: route[key] for key in ("provider", "model", "effort", "binding_key", "policy_hash")}
                    scope.update(project=project, settings=settings, role=prior_role, operation="implementation", risk="routine")
                    recovery.write_text(json.dumps(dict(kind="recover-work-v1", goal_id="prior-direct", scope=scope,
                        assignment_id=prepared["assignment_id"], brief=brief, prompt=prepared["prompt"])))
                    recovery.chmod(0o600)
                    self.assertTrue(d.guidance.record(self.root, recovery)["recovered"])
            if outcome == "missing-role":
                del prior_seat["labels"]["role"]
            if outcome == "reader-label":
                prior_seat["labels"]["role"] = "QA"
            if outcome.startswith("moved-") or outcome == "legacy-moved":
                prior_seat["workspaceId"] = "other-workspace"
                if outcome != "moved-verified":
                    del prior_seat["labels"]["task"]
                if outcome == "moved-reassessed":
                    self.reassess("prior-direct")
                if outcome == "legacy-moved":
                    with d.guidance._history(d.guidance._config(self.root)[0]) as db:
                        if db.execute("SELECT 1 FROM sqlite_master WHERE name='pin_work'").fetchone():
                            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (prepared["assignment_id"],))
            if outcome.startswith("other-"):
                original, prior_seat["entries"] = prior_seat["entries"], []
                sender = str(uuid.uuid4()) if outcome == "other-lead" else LEAD
                def add(item):
                    self.world.add_entry(prior_seat, item, "original-turn")
                if outcome == "other-lead":
                    add(self.world.peer(sender, "DEV • SYN-9 • Previous job\nPlacement check only. Reply READY and stop.", str(uuid.uuid4())))
                add(self.world.peer(sender, prepared["prompt"], str(uuid.uuid4())))
                if outcome in ("other-hint", "other-lead"):
                    add(self.world.peer(sender, "Also check the empty case.", str(uuid.uuid4())))
                if outcome in ("other-restart", "other-unknown"):
                    self.enterContext(patch.object(d.continuation, "resume_prompt", return_value="Resume working."))
                    text = "Resume working." if outcome == "other-restart" else "Unverified order"
                    add(dict(type="user_message", messageId=str(uuid.uuid4()), text=text))
                for entry in original[1:]:
                    add(entry["item"])
            self.world.archive_worker(previous)
        second = lead.BUILD_BRIEF if outcome == "repeat" else lead.FIX_BRIEF
        for goal, brief in (("build-01", lead.BUILD_BRIEF), ("ordinary-02", second)):
            if goal == "ordinary-02" and outcome == "replacement":
                self.world.close_worker(worker)
                self.world.account_override = "acct-red2"
                deadline = utc_after(5500)
                self.world.write()
                route = self.route(binding)
            if goal == "ordinary-02" and later:
                deadline = (first_expiry + timedelta(seconds=later)).strftime("%Y-%m-%dT%H:%M:%SZ")
            assignment = self.write_assignment(goal, "DEV", "implementation", risk, brief)
            placement = self.write_placement(goal, commit=revision, bundle=None,
                                             digest=None, expires=deadline)
            blocked = (historical and not outcome.startswith("other-")
                       and (not verified or outcome == "moved-reassessed"))
            if blocked or (goal == "ordinary-02" and outcome in (
                    "replacement", "interleaved", "failed", "superseded")):
                before = len(self.world.requests())
                with self.assertRaisesRegex(d.DispatchError, "explicit correction"):
                    self.deliver(assignment, placement, binding=binding)
                self.assertEqual(len(self.world.requests()), before)
                if later:
                    self.assertEqual(self.state("build-01")["attempts"][-1]["placement_expiry"],
                                     first_expiry.strftime("%Y-%m-%dT%H:%M:%SZ"))
                    return
                # Recreate the older dispatcher's admission for the remaining
                # history assertions. No mock survives into the correction.
                with patch.object(d, "_writer_admission", return_value=None):
                    receipt = self.deliver(assignment, placement, binding=binding)
            else:
                receipt = self.deliver(assignment, placement, binding=binding)
            self.assertEqual(receipt["status"], "accepted")
            attempt = self.state(goal)["attempts"][-1]
            worker = attempt["agent_id"]
            if goal == "ordinary-02" and later:
                self.assertEqual(outcome, "verified")
                self.assertEqual(worker, self.state("build-01")["attempts"][-1]["agent_id"])
                return
            if goal == "ordinary-02":
                seat = self.world.agents[worker]
                if outcome in ("hint", "foreign"):
                    sender = LEAD if outcome == "hint" else str(uuid.uuid4())
                    self.world.add_entry(seat, self.world.peer(
                        sender, self.signature + "Check the boundary case too.", str(uuid.uuid4())), seat["current_turn"])
                if outcome == "duplicate":
                    self.world.add_entry(seat, deepcopy(seat["entries"][-1]["item"]), seat["current_turn"])
                if outcome in ("zero", "fake-zero", "zero-before"):
                    if outcome == "zero":
                        self.world.add_entry(seat, dict(type="assistant_message",
                            text="[System Error] Rate limit exceeded\n\ncode: rate_limit"),
                            seat["current_turn"])
                    self.world.add_entry(seat, dict(type="user_message", messageId=str(uuid.uuid4()),
                                                   text=d._ZERO_SUB_CONTINUE), "continuation")
                    if outcome == "zero-before":
                        self.world.add_entry(seat, dict(type="assistant_message",
                            text="[System Error] Rate limit exceeded\n\ncode: rate_limit"),
                            seat["current_turn"])
                if outcome == "restart":
                    self.enterContext(patch.object(d.continuation, "resume_prompt", return_value="Resume working."))
                    self.world.add_entry(seat, dict(type="user_message", messageId=str(uuid.uuid4()),
                                                   text="Resume working."), seat["current_turn"])
                if outcome == "unknown":
                    self.world.add_entry(seat, dict(type="user_message", messageId=str(uuid.uuid4()),
                                                   text="Unproven instruction"), seat["current_turn"])
                if outcome == "changed":
                    item = seat["entries"][-1]["item"]
                    self.assertEqual(item["callId"], "paseo-agent-message:" + attempt["accepted_id"])
                    item["agentMessage"]["text"] = "Check the boundary case too."
            if goal != "ordinary-02" or outcome != "superseded":
                revision = self.commit_file(goal + ".txt", goal)
            self.finish(worker, "Committed " + goal)
            self.world.write()
            result = ("verified" if goal == "build-01" and outcome not in
                      ("failed", "superseded", "replacement") else "failed")
            _, evidence = self.record(goal, outcome=result, executor=worker,
                                      evidence={"revision": revision, "findings": findings, "goal": goal})
            if goal == "build-01":
                original = (goal, attempt, evidence)
                if outcome == "interleaved":
                    direct = self.record_failed_guidance(
                        "direct-01", role="DEV", operation="implementation", risk="routine",
                        brief="DEV • SYN-2 • Independent order", route=route, executor=worker,
                        verifier=str(uuid.uuid4()), evidence={"revision": revision})
                    seat = self.world.agents[worker]
                    self.world.add_entry(seat, self.world.peer(
                        LEAD, direct["prepared"]["prompt"], str(uuid.uuid4())), "direct")
                    self.world.add_entry(seat, dict(type="assistant_message", text="Done"), "direct")
                    self.world.write()
        if outcome == "replacement" or historical:
            self.assertEqual(len(self.world.agents), 2)
        else:
            self.assertTrue(attempt["correction"])
            self.assertEqual(set(self.world.agents), {worker})
        if outcome == "direct-later":
            direct = self.record_failed_guidance(
                "direct-later", role="DEV", operation="implementation", risk="routine",
                brief="DEV • SYN-2 • Later order", route=route, executor=worker,
                verifier=str(uuid.uuid4()), evidence={"revision": revision})
            seat = self.world.agents[worker]
            self.world.add_entry(seat, self.world.peer(
                LEAD, direct["prepared"]["prompt"], str(uuid.uuid4())), "later")
            self.world.add_entry(seat, dict(type="assistant_message", text="Done"), "later")
            self.world.write()
        if outcome == "superseded":
            goal, attempt, evidence = original
        if outcome == "reassessed":
            self.reassess("build-01")
        history = [dict(assignment_id=attempt["assignment_id"], goal_id=goal, evidence=evidence,
                        rejected_commit=revision, findings=findings, round=1)]
        intent = dict(id="correct-03", failed_assignment_id=attempt["assignment_id"],
                      failed_goal_id=goal, evidence=evidence,
                      evidence_path=str(self.root / f"{goal}.evidence.json"),
                      rejected_commit=revision, findings=findings, prior_owner=LEAD,
                      slot=d.guidance._hash(["p", "w"]), risk="routine",
                      original_expires_at=deadline, remaining_budget=1200,
                      rejection_history=history, agent_id=worker, role="DEV",
                      operation="implementation", mode=self.mode(route["provider"]),
                      binding_key=binding, original_commit=attempt["placement_commit"], round=1,
                      **{k: route[k] for k in ("account", "provider", "model", "effort", "policy_hash")})
        assignment = self.write_assignment("explicit-03", "DEV", "implementation", "routine",
            lead.FIX_BRIEF + f"\nFindings: {findings}\nRejected revision: {revision}")
        expiry = utc_after(1100)
        if outcome == "replacement":
            expiry = (first_expiry + timedelta(seconds=802)).strftime("%Y-%m-%dT%H:%M:%SZ")
            intent["remaining_budget"] = 5000
        if outcome in ("other-legacy", "other-unproven"):
            with d.guidance._history(self.project) as db:
                db.execute("DELETE FROM pin_work WHERE assignment_id=?", (prepared["assignment_id"],))
        placement = self.write_placement("explicit-03", commit=revision, bundle=None,
                                         digest=None, correction=intent, expires=expiry)
        before = len(self.world.requests())
        if outcome == "subscribe":
            def adverse(*_args, **_kwargs):
                self.reassess("build-01")
                return True

            with patch.object(d.follow, "subscribe", side_effect=adverse) as subscribe:
                with self.assertRaisesRegex(ValueError, "history proof"):
                    self.deliver(assignment, placement, binding=binding)
                subscribe.assert_called_once()
            self.assertEqual(len(self.world.requests()), before + 1)
        elif outcome == "during":
            send = d._send_ready

            def reassess_after_ready(*args, **kwargs):
                result = send(*args, **kwargs)
                self.reassess("build-01")
                return result

            with patch.object(d, "_send_ready", side_effect=reassess_after_ready):
                with self.assertRaisesRegex(ValueError, "history proof"):
                    self.deliver(assignment, placement, binding=binding)
            self.assertEqual(len(self.world.requests()), before + 1)
        elif outcome in ("verified", "late", "extend", "control", "repeat", "hint", "archived-success", "restart", "zero", "zero-before",
                         "other-restart", "other-hint", "other-lead", "other-failed", "moved-verified",
                         "changed-role-verified", "other-pending", "other-restored", "other-visible", "other-legacy"):
            expected_workers = set(self.world.agents)
            self.assertEqual(self.deliver(assignment, placement, binding=binding)["status"], "accepted")
            self.assertEqual(self.state("explicit-03")["attempts"][-1]["agent_id"], worker)
            self.assertEqual(set(self.world.agents), expected_workers)
            if outcome not in ("late", "extend", "control"):
                return
            self.finish(worker, "Submitted revision")
            self.world.write()
            revision = self.commit_file("next.txt", "next")
            _, evidence = self.record("explicit-03", executor=worker, evidence={"revision": revision})
            identity = self.state("explicit-03")["attempts"][-1]["assignment_id"]
            history.append(dict(assignment_id=identity, goal_id="explicit-03", evidence=evidence,
                                rejected_commit=revision, findings=findings, round=2))
            intent.update(id="correct-04", round=2, failed_assignment_id=identity,
                          failed_goal_id="explicit-03", rejected_commit=revision, evidence=evidence,
                          evidence_path=str(self.root / "explicit-03.evidence.json"), remaining_budget=900)
            assignment = self.write_assignment("explicit-04", "DEV", "implementation", "routine",
                lead.FIX_BRIEF + f"\nFindings: {findings}\nRejected revision: {revision}")
            intent["recovery_authorization"] = dict(
                owner=LEAD, worker=worker, goal="explicit-04", evidence=evidence,
                reason="The second review isolates a remaining case.")
            if outcome == "extend":
                intent["original_expires_at"] = (first_expiry + timedelta(seconds=3)).strftime("%Y-%m-%dT%H:%M:%SZ")
            placement = self.write_placement("explicit-04", commit=revision, bundle=None,
                                             digest=None, correction=intent, expires=utc_after(800))
            if outcome == "extend":
                before = len(self.world.requests())
                with self.assertRaisesRegex(ValueError, "original limits changed"):
                    self.deliver(assignment, placement, binding=binding)
                self.assertEqual(len(self.world.requests()), before)
            elif outcome == "late":
                self.reassess("build-01")
                before = len(self.world.requests())
                with self.assertRaisesRegex(ValueError, "history proof"):
                    self.deliver(assignment, placement, binding=binding)
                self.assertEqual(len(self.world.requests()), before)
            else:
                self.assertEqual(self.deliver(assignment, placement, binding=binding)["status"], "accepted")
        else:
            with self.assertRaisesRegex(ValueError, "Ordinary correction|superseded|history proof|accepted dispatch"):
                self.deliver(assignment, placement, binding=binding)
            self.assertEqual(len(self.world.requests()), before)

    def prior_order(self, outcome, *, hint=False):
        revision = self.original_commit
        if outcome in ("descendant", "unlinked"):
            revision = self.commit_file("earlier.txt", "revision")
        baseline = self.commit_file("unrelated.txt", "gap") if outcome == "unlinked" else revision
        case = self.make_native_case(baseline=baseline)
        worker = case["worker"]
        prior = self.record_failed_guidance(
            "prior-rejection", role="SWE", operation="implementation",
            risk="routine" if outcome.endswith("other") else "consequential",
            brief={"unrelated": "SWE • SYN-9 • Other ticket"}.get(
                outcome, "SWE • SYN-2 • Earlier failure"),
            route=case["route"], executor=worker, verifier=str(uuid.uuid4()),
            evidence={"revision": revision,
                      "deadline": utc_after(3700) if outcome == "deadline-other" else None})
        # Vary only the earlier settlement in the isolated fixture ledger.
        identity = prior["assignment_id"]
        with d.guidance._history(d.guidance._config(self.root)[0]) as db:
            if outcome == "unproven":
                # Legacy row without a typed order, no longer publishable.
                prompt = "Unknown\n\nLegacy prompt"
                prior["prepared"]["prompt"] = prompt
                db.execute("UPDATE pins SET brief_hash=?, prompt_hash=? WHERE assignment_id=?",
                           (d.guidance._hash("Unknown"), d._sha(prompt), identity))
                db.execute("DELETE FROM pin_work WHERE assignment_id=?", (identity,))
            if outcome == "missing":
                db.execute("DELETE FROM results WHERE assignment_id=?", (identity,))
            elif outcome in ("intervention", "inconclusive", "reassessed"):
                db.execute("UPDATE results SET outcome=? WHERE assignment_id=?",
                           ("verified" if outcome == "reassessed" else outcome, identity))
                if outcome == "reassessed":
                    db.execute("INSERT INTO reassessments VALUES (NULL,?,?,?,?,?)",
                               (identity, prior["evidence_hash"], "a"*64, "b"*64, "c"*64))
        seat = self.world.agents[worker]
        entries, seat["entries"] = seat["entries"], []
        self.world.add_entry(seat, self.world.peer(
            LEAD, prior["prepared"]["prompt"], str(uuid.uuid4())), "earlier")
        if hint:
            self.world.add_entry(seat, self.world.peer(
                LEAD, self.signature + "Please include the empty case.", str(uuid.uuid4())), "earlier")
        for entry in entries:
            self.world.add_entry(seat, entry["item"], "original-turn")
        self.world.close_worker(worker)
        if outcome in ("complete", "complete-other", "descendant", "unlinked", "deadline-other", "receipt"):
            placement = json.loads(case["placement"].read_text())
            correction = placement["correction"]
            correction["recovery_authorization"] = dict(
                owner=LEAD, worker=worker, goal=case["correction_goal"], evidence=correction["evidence"],
                reason="The retained receipts identify the earlier failure.")
            correction["round"] = 2
            correction["rejection_history"][0]["round"] = 2
            correction["rejection_history"].insert(0, dict(
                assignment_id=identity, goal_id="prior-rejection", round=1,
                evidence=prior["evidence_hash"], rejected_commit=revision,
                evidence_path=str(self.root / "prior-rejection.failed-evidence.json")))
            case["placement"].write_text(json.dumps(placement))
        if outcome == "receipt":
            path = self.root / "prior-rejection.failed-evidence.json"
            data = json.loads(path.read_text())
            data["evidence"]["check"] = "edited"
            path.write_text(json.dumps(data))
        refusal = {"receipt": "Earlier rejection", "unlinked": "baseline", "deadline-other": "earlier deadline",
                   "unproven": "Unproven earlier task"}
        if outcome in refusal:
            with self.assertRaisesRegex(ValueError, refusal[outcome]):
                self.deliver(case["assignment"], case["placement"])
            self.assertFalse(self.world.requests())
            return
        if outcome in ("complete-other", "complete", "descendant", "unrelated"):
            self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
            return
        with self.assertRaisesRegex(ValueError, "earlier failed|earlier unsettled"):
            self.deliver(case["assignment"], case["placement"])
        self.assertFalse(self.world.requests())

    def test_same_checkout_confirms_terminal_reply(self):
        case = self.make_native_case()
        self.assertEqual(self.deliver(case["assignment"], case["placement"])["status"], "accepted")
        self.assert_final_reply(case)

    def test_unattested_module_placement_refused(self):
        case = self.make_native_case()
        place = json.loads(case["placement"].read_text())
        place["correction"]["module_placement"] = {
            "catalog": str(self.workspace), "module": str(self.cwd),
            "catalog_commit": self.workspace_commit,
        }
        case["placement"].write_text(json.dumps(place))
        with self.assertRaises(ValueError):
            self.deliver(case["assignment"], case["placement"])
        self.assertFalse(self.world.requests())

    def test_long_history_with_readiness_reaches_only_original_worker(self):
        case = self.make_native_case()
        worker = case["worker"]
        seat = self.world.agents[worker]
        entries = [entry["item"] for entry in seat["entries"]]
        seat["entries"] = []
        ready = self.world.peer(LEAD, "Placement check only. Reply READY and stop.", str(uuid.uuid4()))
        self.world.add_entry(seat, ready, "ready")
        self.world.add_entry(seat, dict(type="assistant_message", text="READY"), "ready")
        for row in entries[:2]:
            self.world.add_entry(seat, row, "original-turn")
        for i in range(1100):
            self.world.add_entry(seat, dict(entries[1], callId=f"work-{i}"), "original-turn")
        for row in entries[2:]:
            self.world.add_entry(seat, row, "original-turn")
        self.world.close_worker(worker)
        result = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(set(self.world.agents), {worker})

    def test_unavailable_original_engineer_refuses_then_same_worker_recovers(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        worker = case["worker"]
        # The original provider login/session is unavailable at native readiness.
        self.world.agents[worker]["providerUnavailable"] = True
        self.world.agents[worker]["lastError"] = "Provider unavailable"
        self.world.write()
        before_agents = set(self.world.agents)
        before_requests = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "unavailable"):
            self.deliver(case["assignment"], case["placement"])
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(len(self.world.requests()), before_requests)
        self.assertEqual(self.world.agents[worker]["messages"], [])
        state = self.state(case["correction_goal"])
        self.assertEqual(state["phase"], "placing")
        reserved = state["attempts"][-1]["correction"]
        # Recovery keeps the exact original engineer and reserved message ID.
        self.world.agents[worker]["providerUnavailable"] = False
        self.world.agents[worker]["lastError"] = None
        self.world.write()
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(set(self.world.agents), before_agents)
        messages = self.world.agents[worker]["messages"]
        self.assertEqual([m["kind"] for m in messages], ["ready", "order"])
        self.assertEqual(messages[0]["message_id"], case["message_id"])
        self.assertEqual(messages[1]["message_id"], reserved["order_message_id"])
        self.assertEqual(len(self.world.requests()), before_requests + 2)

    def test_archived_deleted_busy_and_ambiguous_predecessors_fail_closed(self):
        cases = [
            ("archived", lambda c: self.world.archive_worker(c["worker"])),
            ("deleted", lambda c: self.world.delete_worker(c["worker"])),
            (
                "busy",
                lambda c: (
                    self.world.agents[c["worker"]].update(
                        status="running", activeTurn=dict(turnId="busy")
                    ),
                    self.world.write(),
                ),
            ),
            (
                "permission",
                lambda c: (
                    self.world.agents[c["worker"]].update(
                        pendingPermissions=[dict(id="perm-1", tool="shell")]
                    ),
                    self.world.write(),
                ),
            ),
            (
                "extra-operation-label",
                lambda c: (
                    self.world.agents[c["worker"]]["labels"].update(
                        operation=c["original_goal"]
                    ),
                    self.world.write(),
                ),
            ),
            (
                "missing-parent-label",
                lambda c: (
                    self.world.agents[c["worker"]]["labels"].pop(
                        "paseo.parent-agent-id", None
                    ),
                    self.world.write(),
                ),
            ),
        ]
        make_case = self.make_native_case
        for name, mutate in cases:
            with self.subTest(case=name):
                self.tearDown()
                self.setUp()
                case = make_case(message_id=str(uuid.uuid4()))
                mutate(case)
                before_agents = set(self.world.agents)
                before_requests = len(self.world.requests())
                before_messages = {
                    identity: len(agent["messages"])
                    for identity, agent in self.world.agents.items()
                }
                with self.assertRaises(ValueError):
                    self.deliver(case["assignment"], case["placement"])
                self.assertEqual(set(self.world.agents), before_agents)
                self.assertEqual(len(self.world.requests()), before_requests)
                for identity, count in before_messages.items():
                    self.assertEqual(
                        len(self.world.agents[identity]["messages"]), count
                    )

    def test_native_predecessor_requires_unique_pinned_prompt_and_terminal_work(self):
        cases = [
            ("wrong-prompt", "prompt", None),
            ("error-terminal", "terminal", "[System Error] Connection reset by peer"),
            ("no-terminal", "terminal", None),
            ("duplicate-prompt", "duplicate", None),
            ("earlier-hint", "earlier", None),
        ]
        for name, kind, value in cases:
            with self.subTest(case=name):
                self.tearDown()
                self.setUp()
                if kind == "prompt":
                    case = self.make_native_case(message_id=str(uuid.uuid4()))
                    # Replace the original parent prompt with a mismatched digest.
                    agent = self.world.agents[case["worker"]]
                    for entry in agent["entries"]:
                        item = entry["item"]
                        if item.get("name") == "agent_message" and item.get("callStatus") is None:
                            text = item["agentMessage"]["text"]
                            if text == case["failed"]["prepared"]["prompt"]:
                                item["agentMessage"]["text"] = text + " changed"
                    self.world.write()
                elif kind == "terminal" and value is None:
                    case = self.make_native_case(
                        terminal="placeholder", message_id=str(uuid.uuid4())
                    )
                    agent = self.world.agents[case["worker"]]
                    for entry in agent["entries"]:
                        if entry["item"].get("type") == "assistant_message":
                            entry["item"]["text"] = "   "
                    self.world.write()
                elif kind == "terminal":
                    case = self.make_native_case(
                        terminal=value, message_id=str(uuid.uuid4())
                    )
                elif kind == "duplicate":
                    case = self.make_native_case(message_id=str(uuid.uuid4()))
                    agent = self.world.agents[case["worker"]]
                    self.world.add_entry(
                        agent,
                        self.world.peer(
                            LEAD,
                            case["failed"]["prepared"]["prompt"],
                            str(uuid.uuid4()),
                        ),
                        "duplicate",
                    )
                    self.world.close_worker(case["worker"])
                elif kind == "earlier":
                    case = self.make_native_case(message_id=str(uuid.uuid4()))
                    agent = self.world.agents[case["worker"]]
                    earlier = self.world.peer(LEAD, "Earlier hint", str(uuid.uuid4()))
                    agent["entries"].insert(
                        0,
                        dict(
                            item=earlier,
                            seqStart=0,
                            seqEnd=0,
                            provider=agent["provider"],
                            timestamp="2025-12-31T23:59:59.000Z",
                            turnId=None,
                            sourceSeqRanges=[],
                        ),
                    )
                    # Rebuild the reversed sequence to keep seq monotonic.
                    for index, entry in enumerate(agent["entries"], 1):
                        entry["seqStart"] = entry["seqEnd"] = index
                        entry["sourceSeqRanges"] = [
                            dict(startSeq=index, endSeq=index)
                        ]
                    self.world.close_worker(case["worker"])
                before_agents = set(self.world.agents)
                before_requests = len(self.world.requests())
                with self.assertRaises(ValueError):
                    self.deliver(case["assignment"], case["placement"])
                self.assertEqual(set(self.world.agents), before_agents)
                self.assertEqual(len(self.world.requests()), before_requests)
                self.assertEqual(
                    self.world.agents[case["worker"]]["messages"], []
                )

    def test_correction_intent_limits_risk_and_route_are_enforced(self):
        mutations = [
            ("risk", lambda i, c: i.update(risk="routine")),
            ("owner", lambda i, c: i.update(prior_owner=str(uuid.uuid4()))),
            ("slot", lambda i, c: i.update(slot="0" * 64)),
            ("route", lambda i, c: i.update(account="acct-red2")),
            ("binding", lambda i, c: i.update(binding_key="team/example/check")),
            ("evidence", lambda i, c: i.update(evidence="0" * 64)),
            ("rejected", lambda i, c: i.update(rejected_commit="0" * 40)),
            ("findings", lambda i, c: i.update(findings="Unmentioned finding")),
            ("history", lambda i, c: i["rejection_history"][0].update(round=2)),
            (
                "expired-original",
                lambda i, c: i.update(original_expires_at="2020-01-01T00:00:00Z"),
            ),
            ("over-budget", lambda i, c: i.update(remaining_budget=999999)),
            ("unsupported-extension", lambda i, c: i.update(original_expires_at=utc_after(86400))),
            ("wrong-proof", lambda i, c: i.update(evidence_path=str(c["assignment"]))),
        ]
        for name, mutate in mutations:
            with self.subTest(case=name):
                self.tearDown()
                self.setUp()
                case = self.make_native_case(message_id=str(uuid.uuid4()))
                intent = deepcopy(case["intent"])
                mutate(intent, case)
                placement = self.write_placement(
                    case["correction_goal"],
                    commit=case["rejected"],
                    bundle=Path(json.loads(case["placement"].read_text())["swe_bundle"]),
                    digest=json.loads(case["placement"].read_text())["swe_digest"],
                    correction=intent,
                    expires=json.loads(case["placement"].read_text())["expires_at"],
                )
                before_agents = set(self.world.agents)
                before_requests = len(self.world.requests())
                with self.assertRaises(ValueError):
                    self.deliver(case["assignment"], placement)
                self.assertEqual(set(self.world.agents), before_agents)
                self.assertEqual(len(self.world.requests()), before_requests)

    def test_consequential_admission_requires_live_supervision_and_parent(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        before_agents = set(self.world.agents)
        before_requests = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "supervised|supervision"):
            self.deliver(case["assignment"], case["placement"], supervise=False)
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(len(self.world.requests()), before_requests)

        self.world.write()
        with self.assertRaisesRegex(ValueError, "watcher grant"):
            d.dispatch(
                self.root,
                self.host,
                BINDING_SWE,
                case["assignment"],
                case["placement"],
                (),
                (),
                lambda *_: None,
                supervise=True,
                watch_grant=lambda *_: None,
            )
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(len(self.world.requests()), before_requests)

        with patch.dict(os.environ, {"PASEO_AGENT_ID": lead.LEAD_OTHER}):
            with self.assertRaisesRegex(ValueError, "prior owner|parent|owner"):
                self.deliver(case["assignment"], case["placement"])
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(len(self.world.requests()), before_requests)

        # A fresh consequential assignment without a supervised grant is refused
        # before launch or readiness, with no label-as-authority fallback.
        assignment = self.write_assignment(
            "consequential-dev",
            "DEV",
            "implementation",
            "consequential",
            "DEV • SYN-2 • Supervised change\nDo the work.",
        )
        placement = self.root / "consequential-dev.placement.json"
        placement.write_text(
            json.dumps(
                dict(
                    cwd=str(self.cwd),
                    commit=self.world.git("rev-parse", "HEAD"),
                    project_id="p",
                    workspace_id="w",
                    epic="SYN-1",
                    task="SYN-2",
                    expires_at=lead.EXPIRES,
                )
            )
        )
        before_agents = set(self.world.agents)
        with self.assertRaisesRegex(ValueError, "supervised|supervision"):
            self.deliver(
                assignment,
                placement,
                binding="team/example/make",
                supervise=False,
            )
        self.assertEqual(set(self.world.agents), before_agents)

    def test_interrupted_readiness_retry_reuses_reserved_message_ids(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        worker = case["worker"]
        real = d._send_ready

        def send_and_crash(*args, **kwargs):
            real(*args, **kwargs)
            self.world.process_requests()
            raise RuntimeError("process died after readiness")

        with patch.object(d, "_send_ready", side_effect=send_and_crash):
            with self.assertRaisesRegex(RuntimeError, "process died after readiness"):
                self.deliver(case["assignment"], case["placement"])
        state = self.state(case["correction_goal"])
        self.assertEqual(state["phase"], "placing")
        correction = state["attempts"][-1]["correction"]
        self.assertEqual(correction["message_id"], case["message_id"])
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]], ["ready"]
        )
        self.assertEqual(len(self.world.requests()), 1)
        # Changing the reserved message ID on retry is refused before any effect.
        placement_data = json.loads(case["placement"].read_text())
        tampered_intent = deepcopy(case["intent"])
        tampered_intent["message_id"] = str(uuid.uuid4())
        tampered_data = dict(placement_data)
        tampered_data["correction"] = tampered_intent
        tampered = self.root / "tampered.placement.json"
        tampered.write_text(json.dumps(tampered_data))
        with self.assertRaisesRegex(
            ValueError, "reserved message ID changed|original assignment, owner and pin"
        ):
            self.deliver(case["assignment"], tampered)
        self.assertEqual(len(self.world.requests()), 1)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[worker]["messages"]], ["ready"]
        )
        self.assertEqual(self.state(case["correction_goal"])["phase"], "placing")
        # The retry reconciles the delivered readiness input and never replays it.
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        messages = self.world.agents[worker]["messages"]
        self.assertEqual([m["kind"] for m in messages], ["ready", "order"])
        self.assertEqual(messages[0]["message_id"], case["message_id"])
        self.assertEqual(messages[1]["message_id"], correction["order_message_id"])
        self.assertEqual(len(self.world.requests()), 2)
        self.assertEqual(len(self.world.agents), 1)
        # Correction intent IDs belong to one correction goal only.
        duplicate_brief = (
            "SWE • SYN-2 • Duplicate correction\n"
            f"Findings: {case['findings']}\n"
            f"Rejected revision: {case['rejected']}\n"
            + verified_qa.directive(
                Path(placement_data["swe_bundle"]), placement_data["swe_digest"], role="SWE"
            )
        )
        duplicate_assignment = self.write_assignment(
            "duplicate-correction", "SWE", "implementation", "consequential", duplicate_brief
        )
        duplicate_placement = self.write_placement(
            "duplicate-correction",
            commit=case["rejected"],
            bundle=Path(placement_data["swe_bundle"]),
            digest=placement_data["swe_digest"],
            correction=case["intent"],
            expires=placement_data["expires_at"],
        )
        with self.assertRaisesRegex(ValueError, "already belongs to another goal"):
            self.deliver(duplicate_assignment, duplicate_placement)
        self.assertEqual(len(self.world.requests()), 2)
        self.assertEqual(len(self.world.agents), 1)

    def test_readonly_observation_preserves_the_single_original_engineer(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        worker = case["worker"]
        before_agents = set(self.world.agents)
        before_messages = deepcopy(self.world.agents[worker]["messages"])
        before_requests = len(self.world.requests())
        observed = d.dispatch(
            self.root,
            self.host,
            BINDING_SWE,
            case["assignment"],
            case["placement"],
            (),
            (),
            lambda *_: None,
            observe=True,
        )
        self.assertIn(
            observed["status"],
            ("accepted", "reply_candidate", "running"),
        )
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(self.world.agents[worker]["messages"], before_messages)
        self.assertEqual(len(self.world.requests()), before_requests)

    @unittest.skipUnless(
        lead.HAS_FORMATTER and shutil.which("node"),
        "needs the qualified Paseo formatter and Node",
    )
    def test_provider_auth_recovery_moves_same_engineer_without_replacement(self):
        self.switched_writer(reject=False)

    def test_switch_proofs_cover_every_hop_and_earliest_exclusion(self):
        settings = {"native_switch_bindings": ["build"]}
        policy = d.guidance._hash(settings)
        proof = dict(slot="slot", agent_id="worker", lineage=[])
        rows, history, retired = {}, [], []
        for index, account in enumerate("abcc"):
            goal, pin = f"g{index}", f"a{index}"
            route = dict(account=account, provider=account, mode="auto", effort="high", model="m")
            attempt = dict(route, assignment_id=pin, agent_id="worker", accepted_id="input")
            prior = dict(lineage=list(proof["lineage"]), switch_chain=deepcopy(history),
                         retired=list(retired), failed_goal_id=f"g{index-1}", failed_assignment_id=f"a{index-1}")
            row = dict(slot="slot", phase="accepted", attempts=[attempt], correction_proof=prior,
                       watch_intent="watch", switch_intent=policy)
            if index < 2:
                destination = "bc"[index]
                target = dict(route, account=destination, provider=destination)
                step = dict(accepted_id="id", switch=dict(
                    id="id", source=route, target=target, session="before",
                    intent=dict(composed="order", blocks="proof"),
                    admission=dict(composed="order", session="after", destination=dict(target, blocks="proof"))))
                row["recovery"] = dict(attempts=[step], session="after", watch="watch", switch_policy=policy)
                retired.append(account)
                history.append([goal, d.guidance._hash(row["recovery"])])
            rows[goal] = row
            proof["lineage"].append([pin, goal, "digest"])

        def check(orders=rows, current=route, config=settings, binding="build", chain=proof):
            return d._switch_chain(orders, chain, current, config, binding)

        self.assertEqual(check(), (history, ["a", "b"]))
        for field, value in (("failed_goal_id", "g1"), ("failed_assignment_id", "a1"),
                             ("lineage", []), ("retired", ["b"]), ("switch_chain", [])):
            changed = deepcopy(rows)
            changed["g3"]["correction_proof"][field] = value
            with self.subTest(field=field), self.assertRaises(d.DispatchError):
                check(changed)
        with self.assertRaises(d.DispatchError):
            check(binding="unknown")
        with self.assertRaises(d.DispatchError):
            check(config=dict(settings, revision=2))
        with self.assertRaises(d.DispatchError):
            check(current=dict(route, account="b"))
        changed = deepcopy(rows)
        changed["g3"]["attempts"][0]["account"] = "a"
        with self.assertRaises(d.DispatchError):
            check(changed)
        changed = deepcopy(rows)
        del changed["g2"]["correction_proof"]["switch_chain"]
        with self.assertRaises(d.DispatchError):
            check(changed)
        changed["g2"]["correction_proof"]["handoff"] = history[-1][1]
        self.assertEqual(check(changed), (history, ["a", "b"]))
        changed = deepcopy(rows)
        changed["g1"]["recovery"]["attempts"][0]["switch"]["target"]["account"] = "a"
        with self.assertRaises(d.DispatchError):
            check(changed, current=dict(route, account="a"), chain=dict(proof, lineage=proof["lineage"][:2]))

    def test_retained_order_requires_original_file_and_exact_replay(self):
        route = self.route(lead.BINDING_BUILD)
        old = self.write_assignment("old", "DEV", "implementation", "routine", "DEV • SYN-9 • Earlier work")
        pin = d.guidance.prepare(self.root, route, old)
        identity = pin["assignment_id"]
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (identity,))

        def read(selected=route):
            return d.guidance.retained_work(self.root, old, lambda _: [selected])

        witness = read()
        self.assertEqual(list(witness), [identity])
        with d.guidance._history(self.project) as db:
            def pending(item):
                return d._unresolved_work(db, "DEV", "SYN-2", None, set(), retained=item)
            self.assertFalse(pending(witness))
            for index in (0, 1):
                wrong = deepcopy(witness)
                wrong[identity][index] = "other"
                self.assertEqual(pending(wrong), {identity})
            db.execute("INSERT INTO pin_work VALUES (?,?,?)", (identity, "changed", witness[identity][2]))
            with self.assertRaisesRegex(d.DispatchError, "Changed assignment"):
                pending(witness)
            db.execute("DELETE FROM pin_work WHERE assignment_id=?", (identity,))
        backup = old.with_suffix(".kept")
        old.rename(backup)
        old.symlink_to(backup.name)
        self.assertFalse(read())
        old.unlink()
        old.hardlink_to(backup)
        self.assertFalse(read())
        old.unlink()
        backup.rename(old)
        with patch.object(d.guidance, "prepare", side_effect=AssertionError("do not replay another route")):
            self.assertFalse(read(dict(route, model="another")))
        for field in ("assignment_id", "prompt_hash", "prompt"):
            changed = dict(pin, **{field: pin[field] + "altered"})
            with self.subTest(field=field), patch.object(d.guidance, "prepare", return_value=changed):
                self.assertFalse(read())
        original = old.read_text()
        for key, value in (("brief", "DEV • SYN-2 • Rewritten"), ("goal_id", "forged")):
            old.write_text(json.dumps(dict(json.loads(original), **{key: value})))
            with patch.object(d.guidance, "prepare", side_effect=AssertionError("changed order")):
                self.assertFalse(read())
        old.write_text(original)
        with d.guidance._history(self.project) as db:
            db.execute("UPDATE pins SET assignment_id=? WHERE assignment_id=?", ("e"*64, identity))
        with patch.object(d.guidance, "prepare", side_effect=AssertionError("changed identity")):
            self.assertFalse(read())
        with d.guidance._history(self.project) as db:
            db.execute("UPDATE pins SET assignment_id=? WHERE assignment_id=?", (identity, "e"*64))
        self.assertEqual(read(), witness)
        self.assertIn(identity, d.guidance._inventory(self.root)["unclassified"])

    def test_switch_witnesses_are_bound_to_each_round(self):
        keys = dict(provider="old", model="m", mode="auto", account="a", effort="high")
        fresh = dict(keys, account="b", provider="new")
        last = dict(keys, account="c", provider="last")

        def step(source, target, sid, dest):
            return dict(accepted_id=dest, switch=dict(id=dest, source=dict(source), target=dict(target),
                session=sid, intent=dict(composed="order", blocks="proof"),
                admission=dict(composed="order", session=dest,
                               destination=dict(target, blocks="proof"))))

        row = dict(phase="accepted", watch_intent="W", switch_intent="P",
                   attempts=[dict(keys, agent_id="worker", assignment_id="pin", accepted_id="msg")],
                   recovery=dict(watch="W", switch_policy="P", session="end",
                                 attempts=[step(keys, fresh, "first", "mid"), step(fresh, last, "mid", "end")]))
        intent = dict(last, agent_id="worker", failed_assignment_id="pin")
        self.assertEqual(d._admitted_route(row, intent)[1], ["a", "b"])
        with self.assertRaises(d.DispatchError):
            d._admitted_route(row, dict(intent, account="a"))
        same = deepcopy(row)
        switch = same["recovery"]["attempts"][-1]["switch"]
        switch["target"]["provider"] = switch["admission"]["destination"]["provider"] = fresh["provider"]
        with self.assertRaises(d.DispatchError):
            d._admitted_route(same, dict(intent, provider=fresh["provider"]))
        for path in ("phase", "attempts.0.assignment_id", "attempts.0.agent_id", "watch_intent",
                     "recovery.attempts.1.switch.source.account",
                     "switch_intent", "recovery.attempts.1.switch.session", "recovery.attempts.1.accepted_id",
                     "recovery.attempts.0.switch.admission.destination.model",
                     "recovery.attempts.0.switch.admission.destination.blocks",
                     "recovery.attempts.0.switch.intent.composed", "recovery.session"):
            with self.subTest(path=path):
                data = deepcopy(row)
                node = data
                parts = path.split(".")
                for key in parts[:-1]:
                    node = node[int(key) if key.isdecimal() else key]
                node[parts[-1]] = "changed"
                with self.assertRaises(d.DispatchError):
                    d._admitted_route(data, intent)

    @unittest.skipUnless(lead.HAS_FORMATTER and shutil.which("node"), "needs handoff formatter and Node")
    def test_failed_switched_writer_keeps_proof_and_uses_admitted_route(self):
        self.switched_writer(reject=True)

    @unittest.skipUnless(lead.HAS_FORMATTER and shutil.which("node"), "needs handoff formatter and Node")
    def test_switched_account_also_explicitly_unavailable(self):
        self.switched_writer(reject=True, explicit=True)

    @unittest.skipUnless(lead.HAS_FORMATTER and shutil.which("node"), "needs handoff formatter and Node")
    def test_renewal_never_returns_to_exhausted_account(self):
        self.switched_writer(reject=True, interruption="limit")

    @unittest.skipUnless(lead.HAS_FORMATTER and shutil.which("node"), "needs handoff formatter and Node")
    def test_transport_recovery_keeps_prior_switch_for_next_round(self):
        self.switched_writer(reject=True, interruption="transport")

    @unittest.skipUnless(lead.HAS_FORMATTER and shutil.which("node"), "needs handoff formatter and Node")
    def test_changed_admission(self):
        self.switched_writer(reject=True,interruption="admission")

    @unittest.skipUnless(lead.HAS_FORMATTER and shutil.which("node"), "needs handoff formatter and Node")
    def test_changed_renewal(self):
        self.switched_writer(reject=True,interruption="changed")

    def test_changed_earlier(self):
        ctx=dict(slot="slot",agent_id="subject",role="SWE")
        with patch.object(d,"_ledger_read",return_value=({"g":{"recovery":{"changed":True}}},set())), patch.object(d,"_matching_workers",return_value={}):
            with self.assertRaisesRegex(d.DispatchError,"Provider switch changed during correction"):
                d._reconcile_orders("proj",dict(task="T-1"),ctx,"owner","new",False,expected_chain=[["g","e"*64]])

    def switched_writer(self, *, reject, explicit=False, interruption=None):
        policy = POLICY.replace(
            f"{BINDING_SWE}: build", f"{BINDING_SWE}: chain-opencode"
        )
        (self.config / "fleet.yml").write_text(policy)
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        worker = case["worker"]
        self.assertEqual(case["route"]["provider"], "opencode")
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(self.world.agents[worker]["provider"], "opencode")
        # The original provider account hits its usage limit after the order.
        self.world.usage_limit(worker)
        self.assertIn(
            "order", [m["kind"] for m in self.world.agents[worker]["messages"]]
        )
        before_agents = set(self.world.agents)
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            results = d.supervision.sweep(
                self.root,
                lambda *_: None,
                lambda *_: GRANT,
                watch_grant=lambda *_: GRANT,
            )
        state = self.state(case["correction_goal"])
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(self.world.agents[worker]["provider"], "claude")
        self.assertEqual(len(self.world.switch_calls), 1)
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(len(state["recovery"]["attempts"]), 1)
        step = state["recovery"]["attempts"][0]
        self.assertEqual(step["switch"]["source"]["provider"], "opencode")
        self.assertEqual(step["switch"]["target"]["provider"], "claude")
        self.assertIn("accepted_id", step)
        self.assertIn(
            results[0]["status"] if results else "accepted",
            ("accepted", "history_unconfirmed"),
        )
        if reject:
            self.finish(worker, "Ready for review.")
            self.world.close_worker(worker)
            revision = self.commit_file("round2.txt", "second")
            first = case["correction_goal"]
            _, evidence = self.record(first, outcome="failed", executor=worker,
                                      evidence={"revision": revision})
            attempt = state["attempts"][-1]
            history = case["history"] + [dict(
                assignment_id=attempt["assignment_id"], goal_id=first, evidence=evidence,
                rejected_commit=revision, findings="Still fails", round=2,
            )]
            target = step["switch"]["target"]
            route = dict(case["route"], **{k: target[k] for k in ("provider", "account", "model", "effort")})
            assignment, placement, _ = self.native_bundle_and_intent(
                goal="next-round", original_goal=case["intent"]["failed_goal_id"],
                original_route=route, worker=worker, rejected_commit=revision,
                original_commit=self.original_commit, findings="Still fails",
                title="SWE • SYN-2 • Remaining findings", history=history,
                round_number=2, expires_seconds=1200, remaining_budget=1200,
                failed_goal_id=first, original_expires_at=case["intent"]["original_expires_at"])
            before = len(self.world.requests())
            next_intent = json.loads(placement.read_text())["correction"]
            saved = self.state(first)
            d._admitted_route(saved, next_intent)
            for keys in ("accepted_id", "switch.source.provider", "switch.admission.composed",
                         "switch.admission.session", "switch.target.model", "switch.intent.blocks"):
                with self.subTest(changed=keys):
                    changed = deepcopy(saved)
                    node = changed["recovery"]["attempts"][-1]
                    path = keys.split(".")
                    for key in path[:-1]:
                        node = node[key]
                    node[path[-1]] = "changed"
                    with self.assertRaises(d.DispatchError):
                        d._admitted_route(changed, next_intent)
            with self.assertRaises(d.DispatchError):
                d._admitted_route(saved, dict(next_intent, provider="opencode"))
            self.assertEqual(len(self.world.requests()), before)
            real_chain = d._switch_chain
            calls = []
            def altered(*args):
                chain, retired = real_chain(*args)
                calls.append(deepcopy(chain))
                return [[chain[-1][0], "d"*64]], retired
            if interruption == "admission":
                with patch.object(d, "_switch_chain", side_effect=altered):
                    with self.assertRaisesRegex(d.DispatchError, "Provider switch policy or admission changed"):
                        self.deliver(assignment, placement)
                self.assertTrue(calls)
                self.assertEqual(len(self.world.requests()), before)
                return
            self.assertEqual(self.deliver(assignment, placement)["status"], "accepted")
            self.assertEqual(len(self.world.requests()), before + 2)
            self.assertEqual(set(self.world.agents), {worker})
            second = self.state("next-round")["attempts"][-1]
            self.assertEqual(second["provider"], target["provider"])
            if interruption:
                before = len(self.world.requests())
                if interruption == "limit":
                    self.world.usage_limit(worker)
                else:
                    self.world.fail_turn(worker, "[System Error] Connection reset by peer\n\ncode: unknown")
                with patch.dict(os.environ, {}, clear=False), patch.object(
                    d, "_switch_chain", side_effect=altered if interruption == "changed" else real_chain
                ):
                    os.environ.pop("PASEO_AGENT_ID", None)
                    d.supervision.sweep(self.root, lambda *_: None, lambda *_: GRANT, watch_grant=lambda *_: GRANT)
                if interruption == "changed":
                    self.assertTrue(calls)
                    self.assertEqual(len(self.world.requests()), before, "Changed renewal history must stop before sending")
                    self.assertEqual(self.state("next-round")["recovery"]["attempts"], [])
                    return
                self.assertEqual(len(self.world.switch_calls), 1)
                self.assertEqual(set(self.world.agents), {worker})
                self.assertEqual(self.world.agents[worker]["provider"], target["provider"])
                steps = self.state("next-round")["recovery"]["attempts"]
                if interruption == "limit":
                    self.assertEqual(steps, [])
                    self.assertEqual(len(self.world.requests()), before)
                    return
                self.assertEqual(len(steps), 1)
                self.assertTrue(steps[0].get("accepted_id"))
                self.assertEqual(len(self.world.requests()), before + 1)
            self.finish(worker, "Recheck the remaining finding.")
            self.world.close_worker(worker)
            revision = self.commit_file("round3.txt", "third")
            _, evidence = self.record("next-round", outcome="failed", executor=worker,
                                      evidence={"revision": revision})
            history.append(dict(assignment_id=second["assignment_id"], goal_id="next-round",
                                evidence=evidence, rejected_commit=revision, findings="Third failure", round=3))
            job, place, _ = self.native_bundle_and_intent(
                goal="round-three", original_goal=case["intent"]["failed_goal_id"], original_route=route,
                worker=worker, rejected_commit=revision, original_commit=self.original_commit,
                findings="Third failure", title="SWE • SYN-2 • Correct remaining findings", history=history,
                round_number=3, expires_seconds=840, remaining_budget=840, failed_goal_id="next-round",
                original_expires_at=case["intent"]["original_expires_at"])
            unavailable = (case["route"]["account"],) if explicit else ()
            self.assertEqual(self.deliver(job, place, unavailable=unavailable)["status"], "accepted")
            last = self.state("round-three")["attempts"][-1]
            self.assertEqual((last["agent_id"], last["provider"]), (worker, target["provider"]))
            return
        recorded, _ = self.record(
            case["correction_goal"],
            outcome="verified",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": case["rejected"], "check": "provider recovery"},
        )
        self.assertTrue(recorded["recorded"])
        self.assertEqual(len(self.world.agents), 1)

    def test_materialized_layout_correction_and_watcher_drift_refusal(self):
        # Materialized baseline carries the committed generation manifest; the
        # correction baseline is that qualified materialized revision.
        (self.cwd / ".github").mkdir()
        (self.cwd / ".github" / "agentic-config.lock.json").write_text("{}\n")
        self.git_at(self.cwd, "add", ".github/agentic-config.lock.json")
        self.git_at(self.cwd, "commit", "-qm", "materialized baseline")
        materialized_base = self.world.git("rev-parse", "HEAD")
        worker = str(uuid.uuid4())
        route = self.route()
        title = "SWE • SYN-2 • Supervised corrections"
        original_brief = f"{title}\nMaterialized original implementation."
        rejected = self.commit_file("materialized-rejected.txt", "rejected\n")
        failed = self.record_failed_guidance(
            "materialized-01",
            role="SWE",
            operation="implementation",
            risk="consequential",
            brief=original_brief,
            route=route,
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"check": "initial", "revision": rejected, "baseline": materialized_base},
        )
        self.native_worker(
            title=title,
            prompt=failed["prepared"]["prompt"],
            terminal="Initial materialized implementation.",
            provider=route["provider"],
            model=route["model"],
            mode=self.mode(route["provider"]),
            effort=route["effort"],
            identity=worker,
        )
        findings = "Generated/materialized guidance drift"
        history = [
            {
                "assignment_id": failed["assignment_id"],
                "goal_id": "materialized-01",
                "evidence": failed["evidence_hash"],
                "rejected_commit": rejected,
                "findings": findings,
                "round": 1,
            }
        ]
        wd, md = "5" * 64, "6" * 64
        bundle = self.root / "materialized-bundle"
        digest, directive = write_swe_bundle(
            bundle,
            cwd=self.cwd,
            commit=rejected,
            workspace=self.workspace,
            workspace_commit=self.workspace_commit,
            baseline=materialized_base,
            layout="materialized",
            source_commit=self.workspace_commit,
            manifest=sha_file(self.cwd / ".github/agentic-config.lock.json"),
            workspace_digest=wd,
            module_digest=md,
        )
        brief = (
            "SWE • SYN-2 • Correct materialized findings\n"
            f"Findings: {findings}\nRejected revision: {rejected}\n"
            f"{directive}"
        )
        assignment = self.write_assignment(
            "materialized-02", "SWE", "implementation", "consequential", brief
        )
        intent = {
            "id": "correction-materialized-02",
            "failed_assignment_id": failed["assignment_id"],
            "failed_goal_id": "materialized-01",
            "evidence": failed["evidence_hash"],
            "rejected_commit": rejected,
            "findings": findings,
            "prior_owner": LEAD,
            "slot": d.guidance._hash(["p", "w"]),
            "risk": "consequential",
            "original_expires_at": self.original_deadline,
            "evidence_path": str(self.root / "materialized-01.failed-evidence.json"),
            "remaining_budget": 3600,
            "rejection_history": history,
            "agent_id": worker,
            "role": "SWE",
            "operation": "implementation",
            "account": route["account"],
            "provider": route["provider"],
            "model": route["model"],
            "effort": route["effort"],
            "mode": self.mode(route["provider"]),
            "binding_key": BINDING_SWE,
            "policy_hash": route["policy_hash"],
            "original_commit": materialized_base,
            "round": 1,
            "workspace_guidance_digest": wd,
            "module_guidance_digest": md,
        }
        placement = self.write_placement(
            "materialized-02",
            commit=rejected,
            bundle=bundle,
            digest=digest,
            correction=intent,
            expires=utc_after(3600),
        )
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)
        state = self.state("materialized-02")
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(len(self.world.agents), 1)
        # Same-goal resumption permits proven writer progress outside instruction
        # paths, while a fresh qualification of the same checkout stays strict.
        (self.cwd / "writer-progress.txt").write_text("progress\n")
        self.world.agents[worker]["status"] = "idle"
        self.world.agents[worker]["current_turn"] = None
        self.world.write()
        with self.assertRaisesRegex(ValueError, "Checkout is not clean"):
            d.continuation.snapshot(json.loads(placement.read_text()))
        d.continuation.snapshot(json.loads(placement.read_text()), allow_descendant=True)
        observed = d.dispatch(
            self.root,
            self.host,
            BINDING_SWE,
            assignment,
            placement,
            (),
            (),
            lambda *_: None,
            observe=True,
        )
        self.assertEqual(observed["status"], "accepted", observed)
        self.assertEqual((self.cwd / "writer-progress.txt").read_text(), "progress\n")
        # Instruction drift in the materialized checkout is refused at observation.
        agents_before = set(self.world.agents)
        requests_before = len(self.world.requests())
        (self.cwd / ".github" / "agentic-config.lock.json").write_text(
            "{\"changed\": true}\n"
        )
        with self.assertRaisesRegex(ValueError, "Instruction drift"):
            d.dispatch(
                self.root,
                self.host,
                BINDING_SWE,
                assignment,
                placement,
                (),
                (),
                lambda *_: None,
                observe=True,
            )
        self.assertEqual(set(self.world.agents), agents_before)
        self.assertEqual(len(self.world.requests()), requests_before)
        self.assertEqual(len(self.world.agents), 1)
        self.assertEqual((self.cwd / "writer-progress.txt").read_text(), "progress\n")

    def test_swe_writer_role_cannot_use_reviewer_pins_or_formal_review(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        worker = case["worker"]
        placement_data = json.loads(case["placement"].read_text())
        # SWE role with a QA bundle is refused before any native effect.
        qa_bundle = self.root / "qa-control"
        qa_bundle.mkdir(mode=0o700)
        qa_links = qa_bundle / "links"
        qa_links.mkdir(mode=0o700)
        source = self.root / "qa-source.md"
        source.write_text("review\n")
        (qa_links / "0001").symlink_to(os.path.relpath(source, qa_links))
        qa_doc = qa_bundle / "QA.md"
        qa_doc.write_text(
            f"Verified QA v1\nCheckout: {self.cwd}\nCommit: {case['rejected']}\n"
            "Read links/0001.\n"
        )
        qa_doc.chmod(0o600)
        qa_digest = verified_qa.pin(qa_bundle, self.cwd, case["rejected"])
        mixed = dict(placement_data)
        mixed.pop("swe_bundle")
        mixed.pop("swe_digest")
        mixed["qa_bundle"] = str(qa_bundle)
        mixed["qa_digest"] = qa_digest
        path = self.root / "mixed.placement.json"
        path.write_text(json.dumps(mixed))
        before_agents = set(self.world.agents)
        before_requests = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "Verified QA requires"):
            self.deliver(case["assignment"], path)
        # QA role with a SWE bundle is likewise refused.
        qa_assignment = self.write_assignment(
            "qa-misbind",
            "QA",
            "independent-verification",
            "routine",
            "QA • SYN-2 • Independent verification\n" + verified_qa.directive(qa_bundle, qa_digest),
        )
        swe_place = dict(placement_data)
        swe_place.pop("correction", None)
        swe_place["correction"] = None
        # Role QA placement has QA pin fields removed; it cannot borrow SWE pins.
        qa_place = dict(swe_place)
        qa_place.pop("correction")
        path2 = self.root / "qa-swe-mixed.placement.json"
        path2.write_text(json.dumps(qa_place))
        with self.assertRaisesRegex(ValueError, "Verified SWE requires"):
            self.deliver(qa_assignment, path2, binding="team/example/check")
        # SWE cannot be assigned an independent reviewer operation or formal review.
        reviewer_assignment = self.write_assignment(
            "swe-reviewer",
            "SWE",
            "independent-verification",
            "routine",
            case["title"] + "\nReviewer operation.\n"
            + verified_qa.directive(
                Path(placement_data["swe_bundle"]),
                placement_data["swe_digest"],
                role="SWE",
            ),
        )
        reviewer_place = dict(placement_data)
        reviewer_place.pop("correction")
        reviewer_path = self.root / "swe-reviewer.placement.json"
        reviewer_path.write_text(json.dumps(reviewer_place))
        with self.assertRaisesRegex(ValueError, "SWE"):
            self.deliver(reviewer_assignment, reviewer_path)
        # Formal review binding is refused for SWE bundles.
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("PASEO_AGENT_ID", None)
            with self.assertRaisesRegex(ValueError, "formal review"):
                d.dispatch(
                    self.root,
                    self.host,
                    BINDING_SWE,
                    case["assignment"],
                    case["placement"],
                    (),
                    (),
                    lambda *_: None,
                    supervise=True,
                    require_watch=True,
                    bind_review=lambda *_: "formal",
                    watch_grant=lambda *_: GRANT,
                )
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(len(self.world.requests()), before_requests)
        self.assertEqual(self.world.agents[worker]["messages"], [])

    def test_fresh_swe_in_split_catalog(self):
        repo = self.workspace.rename(self.root / "catalog-source")
        self.git_at(repo, "worktree", "add", "-qb", "catalog", str(self.workspace))
        self.world.cwd = self.workspace
        bundle = self.root / "fresh-bundle"
        digest, directive = write_swe_bundle(
            bundle, cwd=self.cwd, commit=self.original_commit, workspace=self.workspace,
            workspace_commit=self.workspace_commit)
        assignment = self.write_assignment("fresh", "SWE", "implementation", "consequential",
                                           "SWE • SYN-2 • Implement\n" + directive)
        placement = self.write_placement("fresh", commit=self.original_commit, bundle=bundle, digest=digest)
        self.assertEqual(self.deliver(assignment, placement)["status"], "accepted")
        worker, = self.world.agents.values()
        self.assertEqual(worker["cwd"], str(self.workspace))
        self.assertEqual(self.state("fresh")["attempts"][0]["placement_commit"], self.original_commit)

    def test_original_budget_on_reserved_replay(self):
        case = self.make_native_case(hints=())
        fields = d.guidance._fields(case["assignment"], d.guidance._ASSIGNMENT)
        place = d._placement(case["placement"])
        intent = d._correction(place)
        original = datetime.fromisoformat(intent["original_expires_at"])
        until = original - timedelta(seconds=100)
        now = until - timedelta(seconds=60)
        place["expires_at"] = until.strftime("%Y-%m-%dT%H:%M:%SZ")
        intent["remaining_budget"] = 170
        class Clock(datetime):
            @classmethod
            def now(cls, tz):
                return now
        def check():
            d._correction_validate(intent, fields=fields, place=place, path=self.root,
                                   binding=BINDING_SWE, owner=LEAD, bundle_role="SWE",
                                   policy_hash=self.policy_hash)
        with patch.object(d, "datetime", Clock):
            with self.assertRaisesRegex(ValueError, "exceeds the original budget"):
                check()
            with patch.object(d, "_has_reservation", return_value=True):
                check()

    def test_original_order_requires_exact_limit_lines(self):
        deadline = utc_after(800)
        revision = self.original_commit
        context = dict(original_commit=revision, original_expires_at=deadline,
                       history=[dict(rejected_commit=revision)])
        lines = [f"Baseline: {revision}", f"Expires: {deadline}"]
        d._native_limits({}, context, ["\n".join(lines)])
        for extra in lines:
            with self.subTest(extra=extra), self.assertRaisesRegex(ValueError, "original assignment limits"):
                d._native_limits({}, context, ["\n".join(lines + [extra])])

    def test_legacy_dispatch_requires_exact_accepted_message(self):
        deadline = utc_after(800)
        revision = self.original_commit
        prompt = f"SWE • SYN-2 • Build\nBaseline: {revision}\nExpires: {deadline}"
        identity = str(uuid.uuid4())
        item = self.world.peer(LEAD, prompt, identity)
        attempt = dict(agent_id="worker", accepted_id=identity, placement_expiry=deadline,
                       prompt_hash=d._sha(prompt))
        context = dict(original_commit=revision, original_expires_at=deadline,
                       history=[dict(rejected_commit=revision)])
        with patch.object(d, "_worker_timeline", return_value=dict(agentId="worker", items=[item])):
            d._legacy_limits({}, context, attempt, LEAD)
            for changes in (dict(accepted_id=str(uuid.uuid4())), dict(prompt_hash="0"*64)):
                with self.assertRaisesRegex(ValueError, "placement owner"):
                    d._legacy_limits({}, context, dict(attempt, **changes), LEAD)

    def test_reissued_bundle_cannot_move_the_catalog_baseline(self):
        create = self.native_bundle_and_intent

        def moved(**kwargs):
            (self.workspace / "AGENTS.md").write_text("Changed instructions\n")
            self.git_at(self.workspace, "add", "AGENTS.md")
            self.git_at(self.workspace, "commit", "-qm", "Change catalog")
            self.workspace_commit = self.git_at(self.workspace, "rev-parse", "HEAD")
            kwargs["workspace_digest"] = "a" * 64
            return create(**kwargs)

        with patch.object(self, "native_bundle_and_intent", side_effect=moved):
            with self.assertRaisesRegex(ValueError, "Original workspace or instruction"):
                self.test_ledger_row_correction_reuses_recorded_engineer_and_fresh_bundle()

    def test_ledger_row_correction_reuses_recorded_engineer_and_fresh_bundle(self):
        route = self.route()
        original_goal = "ledger-swe-01"
        correction_goal = "ledger-swe-02"
        wd, md = "1" * 64, "2" * 64
        original_bundle = self.root / "ledger-original-bundle"
        digest, directive = write_swe_bundle(
            original_bundle,
            cwd=self.cwd,
            commit=self.original_commit,
            workspace=self.workspace,
            workspace_commit=self.workspace_commit,
            workspace_digest=wd,
            module_digest=md,
        )
        original_brief = (
            "SWE • SYN-2 • Initial implementation\n"
            "Implement the supervised change.\n"
            f"{directive}"
        )
        original_assignment = self.write_assignment(
            original_goal, "SWE", "implementation", "consequential", original_brief
        )
        original_placement = self.write_placement(
            original_goal,
            commit=self.original_commit,
            bundle=original_bundle,
            digest=digest,
        )
        self.original_deadline = json.loads(original_placement.read_text())["expires_at"]
        receipt = self.deliver(original_assignment, original_placement)
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(len(self.world.agents), 1)
        worker = next(iter(self.world.agents))
        self.assertEqual(self.state(original_goal)["attempts"][-1]["agent_id"], worker)
        self.assertEqual(self.world.agents[worker]["labels"]["role"], "SWE")
        self.assertIn("operation", self.world.agents[worker]["labels"])
        rejected = self.commit_file("ledger-rejected.txt", "rejected work\n")
        self.finish(worker, "Initial implementation complete.")
        recorded, evidence_hash = self.record(
            original_goal,
            outcome="failed",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": rejected, "check": "rejected"},
        )
        self.assertTrue(recorded["recorded"])
        failed_assignment = self.state(original_goal)["attempts"][-1]["assignment_id"]
        findings = "Preserve instruction files and repair the staged workspace"
        history = [
            {
                "assignment_id": failed_assignment,
                "goal_id": original_goal,
                "evidence": evidence_hash,
                "rejected_commit": rejected,
                "findings": findings,
                "round": 1,
            }
        ]
        correction_assignment, correction_placement, intent = self.native_bundle_and_intent(
            goal=correction_goal,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected,
            original_commit=self.original_commit,
            findings=findings,
            title="SWE • SYN-2 • Correct findings",
            history=history,
            workspace_digest=wd,
            module_digest=md,
        )
        before_agents = set(self.world.agents)
        before_messages = deepcopy(self.world.agents[worker]["messages"])
        receipt = self.deliver(correction_assignment, correction_placement)
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(set(self.world.agents), before_agents)
        state = self.state(correction_goal)
        self.assertEqual(state["attempts"][-1]["agent_id"], worker)
        self.assertEqual(state["correction_intent_id"], intent["id"])
        self.assertIs(state["correction_proof"]["native"], False)
        self.assertEqual(
            state["correction_proof"]["failed_assignment_id"], failed_assignment
        )
        self.assertEqual(
            state["correction_proof"]["labels"]["operation"], original_goal
        )
        messages = self.world.agents[worker]["messages"]
        self.assertEqual(
            [m["kind"] for m in messages[len(before_messages):]],
            ["ready", "order"],
        )
        last = messages[-1]["text"]
        self.assertTrue(last.startswith("SWE • SYN-2 • Correct findings\n"))
        self.assertIn(findings, last)
        self.assertIn(rejected, last)
        self.assertIn(
            verified_qa.directive(
                Path(json.loads(correction_placement.read_text())["swe_bundle"]),
                json.loads(correction_placement.read_text())["swe_digest"],
                role="SWE",
            ),
            last,
        )
        # Recording acceptance is separate from independent re-verification.
        evidence = self.root / f"{correction_goal}.self-evidence.json"
        evidence.write_text(
            json.dumps(
                dict(
                    assignment_id=state["attempts"][-1]["assignment_id"],
                    outcome="verified",
                    executor=worker,
                    verifier=worker,
                    evidence={"revision": rejected},
                )
            )
        )
        result = self.root / f"{correction_goal}.self-result.json"
        result.write_text(
            json.dumps(
                dict(
                    assignment_id=state["attempts"][-1]["assignment_id"],
                    outcome="verified",
                    executor=worker,
                    verifier=worker,
                    evidence_path=str(evidence),
                )
            )
        )
        with self.assertRaises(d.guidance.GuidanceError):
            d.guidance.record(self.root, result)
        verified, _ = self.record(
            correction_goal,
            outcome="verified",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": rejected, "check": "independent re-verification"},
        )
        self.assertTrue(verified["recorded"])

    def test_routine_fresh_dispatch_end_to_end_and_readonly_observation(self):
        goal = "routine-dev-01"
        assignment = self.write_assignment(
            goal,
            "DEV",
            "implementation",
            "routine",
            "DEV • SYN-2 • Routine change\nImplement the ordinary routine change.",
        )
        placement = self.write_placement(
            goal,
            commit=self.original_commit,
            bundle=None,
            digest=None,
            expires=lead.EXPIRES,
        )
        receipt = self.deliver(
            assignment,
            placement,
            binding=lead.BINDING_BUILD,
        )
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(len(self.world.agents), 1)
        worker = next(iter(self.world.agents))
        self.assertEqual(self.world.agents[worker]["labels"]["role"], "DEV")
        committed = self.commit_file("routine.txt", "routine change\n")
        self.finish(worker, "Routine change complete.")
        verified, _ = self.record(
            goal,
            outcome="verified",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": committed},
        )
        self.assertTrue(verified["recorded"])
        before_messages = deepcopy(self.world.agents[worker]["messages"])
        observed = d.dispatch(
            self.root,
            self.host,
            lead.BINDING_BUILD,
            assignment,
            placement,
            (),
            (),
            lambda *_: None,
            observe=True,
        )
        self.assertIn(
            observed["status"],
            ("accepted", "reply_candidate", "history_unconfirmed"),
        )
        self.assertEqual(self.world.agents[worker]["messages"], before_messages)
        self.assertEqual(len(self.world.agents), 1)

    def test_correction_launch_refuses_dirty_checkout_and_instruction_history_drift(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        worker = case["worker"]
        before_agents = set(self.world.agents)
        before_messages = deepcopy(self.world.agents[worker]["messages"])
        before_requests = len(self.world.requests())
        (self.cwd / "dirty.txt").write_text("unrelated change\n")
        with self.assertRaisesRegex(ValueError, "Checkout changed|clean"):
            self.deliver(case["assignment"], case["placement"])
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(self.world.agents[worker]["messages"], before_messages)
        self.assertEqual(len(self.world.requests()), before_requests)
        (self.cwd / "dirty.txt").unlink()
        # A transient guarded instruction change later reverted in history is
        # still instruction history drift at the rejected revision.
        original_agents = "# Module instructions\n"
        (self.cwd / "AGENTS.md").write_text("# Drifted instructions\n")
        self.git_at(self.cwd, "add", "AGENTS.md")
        self.git_at(self.cwd, "commit", "-qm", "transient instruction drift")
        (self.cwd / "AGENTS.md").write_text(original_agents)
        self.git_at(self.cwd, "add", "AGENTS.md")
        self.git_at(self.cwd, "commit", "-qm", "revert instruction drift")
        drifted = self.git_at(self.cwd, "rev-parse", "HEAD")
        history = deepcopy(case["history"])
        history[0]["rejected_commit"] = drifted
        assignment, placement, _ = self.native_bundle_and_intent(
            goal=case["correction_goal"],
            original_goal=case["original_goal"],
            original_route=case["route"],
            worker=worker,
            rejected_commit=drifted,
            original_commit=self.original_commit,
            findings=case["findings"],
            title="SWE • SYN-2 • Correct drifted findings",
            history=history,
        )
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            self.deliver(assignment, placement)
        self.assertEqual(set(self.world.agents), before_agents)
        self.assertEqual(self.world.agents[worker]["messages"], before_messages)
        self.assertEqual(len(self.world.requests()), before_requests)

    def test_watcher_transport_resume_keeps_swe_progress_and_branch(self):
        case = self.make_native_case(message_id=str(uuid.uuid4()))
        worker = case["worker"]
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        state = self.state(case["correction_goal"])
        self.assertEqual(state["swe_identity"]["branch"], "task")
        (self.cwd / "writer-progress.txt").write_text("progress\n")
        self.transport_recovery(worker, case["correction_goal"])
        self.assertEqual((self.cwd / "writer-progress.txt").read_text(), "progress\n")
        recorded, _ = self.record(
            case["correction_goal"],
            outcome="verified",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": case["rejected"], "check": "watcher resume"},
        )
        self.assertTrue(recorded["recorded"])
        self.assertEqual(len(self.world.agents), 1)

    def ledger_order_stop_case(
        self,
        *,
        worker_text: str = "stop",
        worker_id: str = WORKER_STOP_ID,
        worker_client: str | None = None,
        worker_texts: tuple[tuple[str, str, str | None], ...] | None = None,
        lead_messages: tuple[tuple[str, str, str], ...] = (),
    ):
        original_goal = "asma-9866-writer-instructions-01"
        first = "asma-9866-writer-instructions-02"
        second = "asma-9866-writer-instructions-03"
        worker = str(uuid.uuid4())
        route = self.route()
        title = "SWE • SYN-2 • Supervised corrections"
        rejected1 = self.commit_file("rejected1.txt", "first rejected\n")
        failed = self.record_failed_guidance(
            original_goal,
            role="SWE",
            operation="implementation",
            risk="consequential",
            brief=f"{title}\nOriginal implementation.",
            route=route,
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"check": "initial", "revision": rejected1},
        )
        self.native_worker(
            title=title,
            prompt=failed["prepared"]["prompt"],
            terminal="Initial implementation.",
            provider=route["provider"],
            model=route["model"],
            mode=self.mode(route["provider"]),
            effort=route["effort"],
            identity=worker,
        )
        findings1 = "B1 staged workspace entries"
        history1 = [
            {
                "assignment_id": failed["assignment_id"],
                "goal_id": original_goal,
                "evidence": failed["evidence_hash"],
                "rejected_commit": rejected1,
                "findings": findings1,
                "round": 1,
            }
        ]
        assignment1, placement1, intent1 = self.native_bundle_and_intent(
            goal=first,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected1,
            original_commit=self.original_commit,
            findings=findings1,
            title="SWE • SYN-2 • Correct findings",
            history=history1,
        )
        for owner, text, message_id in lead_messages:
            self.world.operator_message(owner, text, message_id)
        self.assertEqual(self.deliver(assignment1, placement1)["status"], "accepted")
        texts = worker_texts if worker_texts is not None else (
            (worker_text, worker_id, worker_client),
        )
        for text, identity, client in texts:
            self.world.worker_message(worker, text, identity, client=client)
        self.finish(worker, "Stopped.")
        rejected2 = self.commit_file("rejected2.txt", "second rejected\n")
        recorded, evidence_hash = self.record(
            first,
            outcome="failed",
            executor=worker,
            verifier=str(uuid.uuid4()),
            evidence={"revision": rejected2, "findings": "B1 still fails"},
        )
        self.assertTrue(recorded["recorded"])
        findings2 = "B1 still fails when staged instructions are nested"
        history2 = [
            dict(history1[0], evidence_path=intent1["evidence_path"]),
            {
                "assignment_id": self.state(first)["attempts"][-1]["assignment_id"],
                "goal_id": first,
                "evidence": evidence_hash,
                "rejected_commit": rejected2,
                "findings": findings2,
                "round": 2,
            },
        ]
        assignment2, placement2, intent2 = self.native_bundle_and_intent(
            goal=second,
            original_goal=original_goal,
            original_route=route,
            worker=worker,
            rejected_commit=rejected2,
            original_commit=self.original_commit,
            findings=findings2,
            title="SWE • SYN-2 • Correct remaining findings",
            history=history2,
            round_number=2,
            expires_seconds=1200,
            remaining_budget=1200,
            failed_goal_id=first,
            original_expires_at=intent1["original_expires_at"],
        )
        return dict(
            worker=worker,
            first=first,
            second=second,
            assignment=assignment2,
            placement=placement2,
            intent=intent2,
        )

    def test_operator_stop_after_ledger_order_is_lifted_by_operator_tap(self):
        self.worker_tap()
        case = self.ledger_order_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),)
        )
        self.world.operator_message(LEAD, "continue", LEAD_CONTINUE_ID)
        self.world.write()
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[case["worker"]]["messages"][-2:]],
            ["ready", "order"],
        )

    def test_operator_stop_after_native_order_is_lifted_by_operator_tap(self):
        self.worker_tap()
        self.world.operator_message(LEAD, "stop", LEAD_STOP_ID)
        self.world.operator_message(LEAD, "continue", LEAD_CONTINUE_ID)
        case = self.make_native_case(
            hints=(),
            terminal="Stopped.",
            operator=(WORKER_STOP_ID, "stop"),
        )
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        self.assertEqual(
            [m["kind"] for m in self.world.agents[case["worker"]]["messages"][-2:]],
            ["ready", "order"],
        )
        self.assertEqual(
            self.state(case["correction_goal"])["correction_proof"]["hints"],
            d.guidance._hash(
                [d.guidance._hash([WORKER_STOP_ID, "stop"])]
            ),
        )

    @staticmethod
    def stop_refusal_text(text: str, message_id: str) -> str:
        return "Only Resume worker on the Goal card clears this hold."

    def worker_tap(self):
        # Simulate a decision on exactly the initially observed input and stop history.
        pinned = {}
        def allowed(project, owner, task, worker, inputs, stops):
            current = d.guidance._hash([project, owner, task, worker, inputs, stops])
            return pinned.setdefault(worker, current) == current
        self.enterContext(patch.object(d, "_worker_allowed", side_effect=allowed))

    def test_operator_stop_never_lifted_by_chat(self):
        assignment, placement, goal = self.native_stop_case(lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),))
        self.assert_refusal(assignment, placement, goal, "Only Resume worker")

    def native_stop_case(
        self,
        *,
        lead_messages: tuple[tuple[str, str, str], ...] = (),
        lead_rows: tuple[dict, ...] = (),
        worker_texts: tuple[tuple[str, str, str | None], ...] = (
            ("stop", WORKER_STOP_ID, None),
        ),
        hook=None,
    ):
        for owner, text, message_id in lead_messages:
            self.world.operator_message(owner, text, message_id)
        case = self.make_native_case(hints=(), terminal="Stopped.")
        for text, message_id, client in worker_texts:
            self.world.worker_message(
                case["worker"], text, message_id, client=client, turn="operator-turn"
            )
        for row in lead_rows:
            self.world.lead_chats.setdefault(LEAD, []).append(deepcopy(row))
        if hook is not None:
            self.world.log_hooks[LEAD] = hook
        self.world.write()
        return case["assignment"], case["placement"], case["correction_goal"]

    def ledger_stop_case(self, **kwargs):
        case = self.ledger_order_stop_case(**kwargs)
        return case["assignment"], case["placement"], case["second"]

    def assert_refusal(
        self,
        assignment: Path,
        placement: Path,
        goal: str,
        expected: str,
        *,
        check_reserved: bool = True,
    ) -> ValueError:
        before_requests = len(self.world.requests())
        before_agents = set(self.world.agents)
        before_messages = {
            identity: len(agent["messages"])
            for identity, agent in self.world.agents.items()
        }
        with self.assertRaisesRegex(ValueError, expected) as caught:
            self.deliver(assignment, placement)
        self.assertEqual(len(self.world.requests()), before_requests)
        self.assertEqual(set(self.world.agents), before_agents)
        for identity, count in before_messages.items():
            self.assertEqual(len(self.world.agents[identity]["messages"]), count)
        if check_reserved:
            with d.guidance._history(self.project) as db:
                self.assertIsNone(
                    db.execute("SELECT 1 FROM dispatch WHERE goal=?", (goal,)).fetchone()
                )
                self.assertIsNone(
                    db.execute("SELECT 1 FROM pins WHERE goal_id=?", (goal,)).fetchone()
                )
        return caught.exception

    def test_operator_stop_refused_without_later_lead_message(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),)
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_without_any_lead_message(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=()
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_without_later_lead_message_ledger_walk(self):
        assignment, placement, goal = self.ledger_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),)
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_later_lead_message_is_only_stop(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=(
                (LEAD, "stop", LEAD_STOP_ID),
                (LEAD, "  Stop.  ", LEAD_CONTINUE_ID),
            )
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_later_lead_message_begins_with_stop(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=(
                (LEAD, "stop", LEAD_STOP_ID),
                (LEAD, "Stop everything, please", LEAD_CONTINUE_ID),
            )
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_only_later_input_is_kontor_notice(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=(
                (LEAD, "stop", LEAD_STOP_ID),
                (LEAD, "Goal notice", "kontor-goal-synthetic-1"),
            )
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_only_later_input_is_another_agent(self):
        other = str(uuid.uuid4())
        peer = self.world.peer(other, "continue", str(uuid.uuid4()))
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),),
            lead_rows=(peer,),
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refusal_directs_operator_to_card_for_long_input(self):
        long_text = "This is a much longer operator message that keeps going past forty characters."
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),),
            worker_texts=((long_text, WORKER_STOP_ID, None),),
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text(long_text, WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_lead_message_is_earlier(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=(
                (LEAD, "continue", "msg_1798688000001_early01"),
            )
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_later_message_is_in_another_lead_chat(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=(
                (LEAD, "stop", LEAD_STOP_ID),
                (lead.LEAD_OTHER, "continue", LEAD_CONTINUE_ID),
            )
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_with_other_id_form(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            worker_texts=(
                ("stop", "msg_1798688039648_ABC123", None),
            ),
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            "Original engineer has a later unverified input",
        )

    def test_operator_stop_refused_when_message_and_client_ids_differ(self):
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            worker_texts=(
                ("stop", WORKER_STOP_ID, "msg_1798688039649_other01"),
            ),
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            "Original engineer has a later unverified input",
        )

    def test_operator_stop_refused_while_order_is_not_settled(self):
        self.world.operator_message(LEAD, "continue", LEAD_CONTINUE_ID)
        case = self.make_native_case(hints=(), terminal="Stopped.")
        self.world.worker_message(
            case["worker"], "stop", WORKER_STOP_ID, turn="operator-turn"
        )
        self.world.write()
        with patch.object(d, "_order_settled", return_value=False):
            self.assert_refusal(
                case["assignment"],
                case["placement"],
                case["correction_goal"],
                "Original engineer has a later unverified input",
            )
        with d.guidance._history(self.project) as db:
            self.assertTrue(d._order_recorded(db, case["failed"]["assignment_id"]))

    def test_operator_stop_refused_while_order_is_not_settled_ledger_walk(self):
        assignment, placement, goal = self.ledger_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),)
        )
        with patch.object(d, "_order_recorded", return_value=False):
            self.assert_refusal(
                assignment,
                placement,
                goal,
                "Unconfirmed worker history proof",
            )

    def test_operator_stop_word_rule(self):
        for text in (
            "stop",
            "  Stop.  ",
            "“STOP!”",
            "stopp",
            "HALT!",
            "  halt ",
            "stop please",
            "Stop everything!",
            "stop, do not continue",
            "Stop everything, please",
            "stop now", "please stop", "— stop", "Do not continue",
        ):
            self.assertTrue(d._operator_stop(text), text)
        for text in ("please continue", "continue", "stopped", ""):
            self.assertFalse(d._operator_stop(text), text)

    def test_operator_stop_refused_when_later_input_is_another_row_type(self):
        row = dict(
            type="assistant_message",
            messageId=LEAD_CONTINUE_ID,
            clientMessageId=LEAD_CONTINUE_ID,
            text="continue",
        )
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),),
            lead_rows=(row,),
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_stop_refused_when_later_input_is_quoted_agent_text(self):
        row = dict(
            type="user_message",
            messageId=LEAD_CONTINUE_ID,
            clientMessageId=LEAD_CONTINUE_ID,
            text="continue",
            agentMessage=dict(event="message"),
        )
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "stop", LEAD_STOP_ID),),
            lead_rows=(row,),
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_operator_id_must_match_exactly(self):
        for identity in (WORKER_STOP_ID + "!", WORKER_STOP_ID + "\n", "x" + WORKER_STOP_ID):
            with self.subTest(identity=identity):
                self.assertIsNone(d._operator_text(dict(type="user_message", text="stop",
                                                        messageId=identity, clientMessageId=identity)))

    def test_operator_unicode_punctuation(self):
        for text in ("…stop", "— stop", "«stop»", "„stopp“", "¡Stop!", "• stop", "\u00a0stop"):
            self.assertTrue(d._operator_stop(text), text)

    def test_operator_typed_copy_native(self):
        self.worker_tap()
        case = self.make_native_case(hints=(), terminal="Stopped.")
        self.world.worker_message(case["worker"], case["failed"]["prepared"]["prompt"],
                                  WORKER_STOP_ID, turn="operator-turn")
        self.world.write()
        self.assert_refusal(case["assignment"], case["placement"], case["correction_goal"],
                            "Original engineer has a later unverified input")

    def test_operator_typed_copy_ledger(self):
        self.worker_tap()
        original = self.world.worker_message

        def copy(worker, text, identity, **options):
            prompt = self.world.agents[worker]["messages"][-1]["text"]
            original(worker, prompt, identity, **options)

        with patch.object(self.world, "worker_message", side_effect=copy):
            assignment, placement, goal = self.ledger_stop_case()
        self.assert_refusal(assignment, placement, goal, "Unconfirmed worker history proof")

    def _stop_at_final_check(self, prepare):
        # The host has answered READY. This is the subscription immediately before
        # the final order reconciliation, after earlier checks already succeeded.
        self.worker_tap()
        assignment, placement, goal = prepare()
        before = len(self.world.requests())
        seen = []

        def stop(owner, worker):
            seen.append((owner, self.world.agents[worker]["messages"][-1]["kind"]))
            self.world.operator_message(LEAD, "…stop", "msg_1798689999999_newstop1")
            return True

        with patch.object(d.follow, "subscribe", side_effect=stop):
            # The release error conceals identifiers. Observe the actual late
            # stop and the retained reservation as well as the public refusal.
            with self.assertRaisesRegex(ValueError, "nothing was sent"):
                self.deliver(assignment, placement)
        self.assertEqual(seen, [(LEAD, "ready")])
        self.assertEqual(d._worker_allowed.call_args.args[-1][-1][2], "…stop")
        self.assertEqual(len(self.world.requests()), before + 1)
        self.assertEqual(self.state(goal)["phase"], "placing")
        # A chat reply still cannot lift this new interruption.
        self.world.operator_message(LEAD, "continue", "msg_1798699999999_later")
        self.assert_refusal(assignment, placement, goal, "Only Resume worker", check_reserved=False)

    def test_stop_at_final_check_native(self):
        self._stop_at_final_check(self.native_stop_case)

    def test_stop_at_final_check_ledger(self):
        self._stop_at_final_check(self.ledger_stop_case)

    def test_new_stop_between_first_read_and_last_check_refused(self):
        self.worker_tap()
        world = self.world

        def stop_later():
            world.operator_message(
                LEAD, "stop", "msg_1798689999999_newstop1"
            )

        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            hook=stop_later,
        )
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
        )

    def test_new_stop_between_first_read_and_last_check_refused_ledger_walk(self):
        self.worker_tap()
        assignment, placement, goal = self.ledger_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),)
        )

        def stop_later():
            self.world.operator_message(
                LEAD, "stop", "msg_1798689999999_newstop1"
            )

        self.world.log_hooks[LEAD] = stop_later
        # A stop found at the send guard keeps the existing placing reservation
        # for the retry instruction, like the other checks before sending.
        self.assert_refusal(
            assignment,
            placement,
            goal,
            re.escape(self.stop_refusal_text("stop", WORKER_STOP_ID)),
            check_reserved=False,
        )

    def test_changed_worker_text_between_reads_is_refused(self):
        self.worker_tap()
        world = self.world
        reads = [0]

        def mutate_after_proof_read():
            reads[0] += 1
            if reads[0] == 1:
                world.log_hooks[LEAD] = mutate_after_proof_read
                return
            for agent in world.agents.values():
                for entry in agent["entries"]:
                    if entry["item"].get("messageId") == WORKER_STOP_ID:
                        entry["item"]["text"] = "stop now"

        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            hook=mutate_after_proof_read,
        )
        before_requests = len(self.world.requests())
        with self.assertRaisesRegex(ValueError, "Only Resume worker"):
            self.deliver(assignment, placement)
        self.assertEqual(len(self.world.requests()), before_requests)

    def test_lead_chat_is_not_read_without_typed_text(self):
        def forbidden():
            raise AssertionError("lead chat should not be read")

        self.world.log_hooks[LEAD] = forbidden
        case = self.make_native_case(hints=())
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)

    def test_lead_chat_is_not_read_without_typed_text_ledger_walk(self):
        assignment, placement, goal = self.ledger_stop_case(worker_texts=())

        def forbidden():
            raise AssertionError("lead chat should not be read")

        self.world.log_hooks[LEAD] = forbidden
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)

    def test_order_recorded_requires_results_table_and_outcome(self):
        db = sqlite3.connect(":memory:")
        try:
            self.assertFalse(d._order_recorded(db, "a"))
            db.execute("CREATE TABLE results (assignment_id TEXT, outcome TEXT)")
            db.execute(
                "INSERT INTO results VALUES ('failed', 'failed'), ('open', NULL)"
            )
            self.assertTrue(d._order_recorded(db, "failed"))
            self.assertFalse(d._order_recorded(db, "open"))
            self.assertFalse(d._order_recorded(db, "missing"))
            self.assertFalse(d._order_recorded(db, None))
        finally:
            db.close()

    def test_two_typed_texts_and_one_tap_are_accepted(self):
        self.worker_tap()
        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            worker_texts=(
                ("stop", WORKER_STOP_ID, None),
                ("halt", "msg_1798688039700_second2", None),
            ),
        )
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)

    def test_two_typed_texts_and_one_tap_are_accepted_ledger_walk(self):
        self.worker_tap()
        assignment, placement, goal = self.ledger_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            worker_texts=(
                ("stop", WORKER_STOP_ID, None),
                ("halt", "msg_1798688039700_second2", None),
            ),
        )
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)

    def test_ordinary_lead_message_between_reads_does_not_refuse(self):
        self.worker_tap()
        world = self.world

        def ordinary_later():
            world.operator_message(
                LEAD, "continue with the correction",
                "msg_1798689400000_ordinary1",
            )

        assignment, placement, goal = self.native_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),),
            hook=ordinary_later,
        )
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)

    def test_ordinary_lead_message_between_reads_does_not_refuse_ledger_walk(self):
        self.worker_tap()
        assignment, placement, goal = self.ledger_stop_case(
            lead_messages=((LEAD, "continue", LEAD_CONTINUE_ID),)
        )

        def ordinary_later():
            self.world.operator_message(
                LEAD, "continue with the correction",
                "msg_1798689400000_ordinary1",
            )

        self.world.log_hooks[LEAD] = ordinary_later
        receipt = self.deliver(assignment, placement)
        self.assertEqual(receipt["status"], "accepted", receipt)

    def stop_recovery_case(self, mode):
        self.world.operator_message(LEAD, "stop", LEAD_STOP_ID)
        self.world.operator_message(LEAD, "continue", LEAD_CONTINUE_ID)
        case = self.make_native_case(
            hints=(),
            terminal="Stopped.",
            operator=(WORKER_STOP_ID, "stop"),
        )
        original = case["worker"]
        seat = self.world.agents[original]
        self.world.archive_worker(original)
        if mode == "idle":
            target = str(uuid.uuid4())
            self.world.worker(
                target,
                seat["title"],
                seat["labels"],
                parent=LEAD,
                **{k: seat[k] for k in ("provider", "model", "effort", "mode")},
            )
            self.world.write()
        place = json.loads(case["placement"].read_text())
        intent = place["correction"]
        intent.pop("message_id")
        intent["recovery_authorization"] = dict(
            owner=LEAD,
            worker="auto",
            goal=case["correction_goal"],
            evidence=intent["evidence"],
            reason="Use existing authority on terminal unavailability.",
        )
        case["placement"].write_text(json.dumps(place))
        return case, original

    def test_operator_stop_lift_reaches_reused_worker(self):
        self.worker_tap()
        case, original = self.stop_recovery_case("idle")
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        target = self.state(case["correction_goal"])["attempts"][-1]["agent_id"]
        self.assertEqual(set(self.world.agents) - {original}, {target})
        self.assertIn("order", [m["kind"] for m in self.world.agents[target]["messages"]])

    def test_operator_stop_lift_reaches_replaced_worker(self):
        self.worker_tap()
        case, original = self.stop_recovery_case("fresh")
        receipt = self.deliver(case["assignment"], case["placement"])
        self.assertEqual(receipt["status"], "accepted", receipt)
        target = self.state(case["correction_goal"])["attempts"][-1]["agent_id"]
        self.assertEqual(set(self.world.agents) - {original}, {target})
        self.assertIn("order", [m["kind"] for m in self.world.agents[target]["messages"]])


class InterruptedCorrectionVerification(unittest.TestCase):
    """Real local dispatch and ledger, disposable worker, no product or service calls."""

    def setUp(self):
        import test_fleet_delivery as leases
        lease = self.lease = leases.DeliveryTests()
        lease.setUp()
        self.addCleanup(lease.doCleanups)
        self.h = h = lease.h
        self.world = h.world
        self.world.grant = "c" * 64
        lease.grant = leases.authorize(h, lease.job, lease.place,
                                      limits=dict(financial=[2, 0, 1], compute=[2, 0, 1]))
        # Keep a distinct intervention and builder failure. Neither is a delivery acknowledgement.
        goal = "synthetic-device-review"
        job = h.write_assignment(goal, "QA", "independent-verification", "consequential",
                                 "QA • SYN-2 • Device and migration review")
        qa = d.guidance.prepare(h.root, h.route("team/example/check"), job)
        self.obligations = dict(device="independent device verification pending",
                                migration="dry run only, retain all identifiers and history")
        h.record(goal, outcome="intervention", assignment_id=qa["assignment_id"], evidence=self.obligations)
        _, self.job, self.place = lease.prepare_correction()
        self.agent = self.world.agents[lease.worker]
        self.offset = len(self.agent["messages"])
        self.requests = len(self.world.requests())
        self.evidence = self.results()
        self.assertEqual([row[1] for row in self.evidence], ["intervention", "failed"])

    def results(self):
        with d.guidance._history(self.h.project) as db:
            return db.execute("SELECT assignment_id,outcome,evidence_hash FROM results ORDER BY sequence").fetchall()

    def deliver(self):
        return self.h.deliver(self.job, self.place)

    def state(self):
        return self.h.state("fix")

    def verify_boundary(self, sent):
        self.world.process_requests()
        state = self.state()
        self.assertEqual(self.lease.charges(), 2)
        self.assertEqual(len(state["attempts"]), 1)
        self.assertEqual(state["attempts"][0]["agent_id"], self.lease.worker)
        self.assertEqual(state["correction_proof"]["failed_assignment_id"], self.evidence[1][0])
        self.assertEqual(set(self.world.agents), {self.lease.worker})
        self.assertEqual(self.results()[:2], self.evidence)
        self.assertEqual(sha_file(self.h.root / "synthetic-device-review.evidence.json"), self.evidence[0][2])
        self.assertEqual(sha_file(self.h.root / (self.lease.root + ".evidence.json")), self.evidence[1][2])
        self.assertEqual(len(self.world.requests()), self.requests + 1 + int(sent))
        messages = self.agent["messages"][self.offset:]
        expected = [("ready", self.reservation["correction_message_id"])]
        if sent:
            expected.append(("order", self.reservation["correction_order_message_id"]))
        self.assertEqual([(m["kind"], m["message_id"]) for m in messages], expected)
        self.assertEqual(state["delivery"]["effect"], self.reservation["delivery"]["effect"])
        self.assertEqual(state["correction_intent_id"], self.reservation["correction_intent_id"])
        self.assertEqual(state["correction_proof"], self.reservation["correction_proof"])
        return state

    def interrupted(self, *, sent=False, compact=True):
        target, method = (d.reply, "send") if sent else (d, "_send_ready")
        real = getattr(target, method)

        def lost(*args, **kwargs):
            real(*args, **kwargs)
            self.world.process_requests()
            raise RuntimeError("lost acknowledgement")

        with patch.object(target, method, side_effect=lost), self.assertRaisesRegex(RuntimeError, "lost acknowledgement"):
            self.deliver()
        self.reservation = self.state()
        self.assertEqual(self.reservation["phase"], "sending" if sent else "placing")
        self.verify_boundary(sent)
        if not sent:
            self.lease.now += 301
        entries = self.agent["entries"]
        key = "paseo-agent-message:" + self.reservation["correction_message_id"]
        index, = [i + 1 for i, row in enumerate(entries) if row["item"].get("callId") == key]
        self.assertEqual(entries[index]["item"]["text"], "READY")
        if compact:
            # The same provider projection can be observed after a process restart.
            tail = entries[index:]
            del entries[index:]
            turn = tail[0]["turnId"]
            for status in ("loading", "completed"):
                self.world.add_entry(self.agent, dict(type="compaction", status=status), turn)
            for entry in tail:
                self.world.add_entry(self.agent, entry["item"], entry["turnId"])
            self.world.write()

    def inspect(self):
        previous = self.state()
        before = self.results()
        try:
            return d.dispatch(self.h.root, self.h.host, BINDING_SWE, self.job, self.place,
                              (), (), lambda *_: None, observe=True)
        finally:
            self.assertEqual(self.state(), previous)
            self.assertEqual(self.results(), before)

    def receive(self):
        from unittest.mock import Mock
        from kontor_fleet import delegation

        watch = Mock()
        watch.registration.return_value = self.world.grant
        with patch.dict(os.environ, PASEO_AGENT_ID=self.lease.worker):
            return delegation.accept(self.h.root, "fix", watch)

    def reconcile(self, sent, compact):
        self.interrupted(sent=sent, compact=compact)
        with self.assertRaises(ValueError):
            self.receive()
        for _ in range(2):
            self.assertEqual(self.inspect()["status"], "accepted" if sent else "ready")
            self.verify_boundary(sent)
        for _ in range(2):
            self.assertEqual(self.deliver()["status"], "accepted")
            state = self.verify_boundary(True)
            self.assertEqual(state["phase"], "accepted")
            self.assertEqual(state["attempts"][0]["accepted_id"], self.reservation["correction_order_message_id"])
            self.assertEqual(self.results(), self.evidence)
        self.assertEqual(self.inspect()["status"], "accepted")
        accepted = self.receive()
        self.assertEqual(accepted["status"], "accepted")
        self.assertEqual(accepted["assignment_id"], state["attempts"][0]["assignment_id"])
        self.assertEqual(accepted["revision"], json.loads(self.place.read_text())["commit"])
        self.assertEqual(accepted["executor"], self.lease.worker)
        self.assertEqual(accepted, self.receive())
        self.verify_boundary(True)

    def test_authorized_ready_control(self):
        self.reconcile(False, False)

    def test_acknowledgement_loss_control(self):
        self.reconcile(True, False)

    def test_authorized_after_compaction(self):
        self.reconcile(False, True)

    def test_acknowledgement_loss_after_compaction(self):
        self.reconcile(True, True)

    def test_competing_reply_or_incomplete_compaction_cannot_release(self):
        self.interrupted()
        entries = self.agent["entries"]
        complete = deepcopy(entries)
        for label in ("competing", "unfinished", "missing", "other"):
            with self.subTest(change=label):
                entries[:] = deepcopy(complete)
                if label == "competing":
                    self.world.add_entry(self.agent, entries[-1]["item"], entries[-1]["turnId"])
                elif label == "unfinished":
                    entries.pop(-2)
                elif label == "missing":
                    entries.pop()
                else:
                    self.world.add_entry(self.agent, self.world.peer(LEAD, "Changed request", str(uuid.uuid4())), "extra")
                self.world.write()
                with self.assertRaises(ValueError):
                    self.inspect()
                with self.assertRaises(ValueError):
                    self.deliver()
                self.verify_boundary(False)

    def test_withdrawal_retires_only_proven_unsent_work(self):
        self.interrupted()
        self.lease.grant.write_text(json.dumps(dict(json.loads(self.lease.grant.read_text()), status="cancelled")))
        with self.assertRaisesRegex(ValueError, "cancelled"):
            self.deliver()
        self.verify_boundary(False)
        self.assertTrue(d._never_sent(self.state()))
        verifier = str(uuid.uuid4())
        revision = json.loads(self.place.read_text())["commit"]
        for fresh in (True, False):
            receipt, _ = self.h.record("fix", executor=self.lease.worker, verifier=verifier,
                                       evidence=dict(check="Withdrawn before issuance", revision=revision))
            self.assertEqual(receipt["recorded"], fresh)
            self.assertEqual(receipt["outcome"], "failed")
            state = self.state()
            with d.guidance._history(self.h.project) as db:
                self.assertEqual(d._settled_unsent(db, "fix", state)["assignment_id"], receipt["assignment_id"])
            with self.assertRaises(ValueError):
                self.deliver()
            with self.assertRaises(ValueError):
                self.receive()
            self.verify_boundary(False)
        self.assertEqual(len(self.results()), 3)

    def test_unknown_delivery_stays_reserved_until_the_exact_order_is_visible(self):
        self.world.drop_order = True
        self.interrupted(sent=True, compact=False)
        message = self.agent["messages"][-1]
        self.assertEqual(message["kind"], "order")
        for _ in range(2):
            self.assertEqual(self.inspect()["status"], "uncertain")
            self.assertEqual(self.deliver()["status"], "uncertain")
            self.assertEqual(self.verify_boundary(True)["phase"], "sending")
        # The original input becomes visible late. The transport is never called again.
        turn = "delayed-input"
        self.world.add_entry(self.agent, self.world.peer(LEAD, message["text"], message["message_id"]), turn)
        self.agent.update(current_turn=turn, status="running")
        self.world.write()
        self.assertEqual(self.inspect()["status"], "accepted")
        self.assertEqual(self.state()["phase"], "sending")
        self.assertEqual(self.deliver()["status"], "accepted")
        current = self.verify_boundary(True)
        self.assertEqual(current["attempts"][0]["accepted_id"], message["message_id"])

    def test_lost_reply_is_not_an_unused_reservation(self):
        self.interrupted(sent=True)
        self.assertFalse(d._never_sent(self.state()))
        with self.assertRaises(ValueError):
            self.h.record("fix", executor=self.lease.worker, evidence=dict(check="No reply"))
        self.verify_boundary(True)
        self.assertEqual(self.results(), self.evidence)

    def test_changed_owner_cannot_issue_even_after_restart(self):
        self.interrupted()
        with patch.dict(os.environ, PASEO_AGENT_ID=lead.LEAD_OTHER):
            with self.assertRaisesRegex(ValueError, "owner|parent|authority|mandate"):
                self.deliver()
        self.verify_boundary(False)

    def test_closed_worker_stays_reserved_without_an_authorized_replacement(self):
        self.interrupted()
        self.world.close_worker(self.lease.worker)
        with self.assertRaises(ValueError):
            self.deliver()
        self.verify_boundary(False)


if __name__ == "__main__":
    unittest.main()

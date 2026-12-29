"""Owner-pinned QA and ordinary audit instructions through dispatch and recovery."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import ExitStack
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
sys.path.insert(0, str(Path(__file__).resolve().parent))
from kontor_fleet import continuation, dispatch, verified_qa  # noqa: E402

import test_fleet_dispatch as legacy  # noqa: E402

REAL_CHECK_OUTPUT = subprocess.check_output
REAL_SNAPSHOT = continuation.snapshot
GOAL = "test-1"
DIGEST = hashlib.sha256(b"{}").hexdigest()


class Fixture(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.main = self.base / "main"
        self.main.mkdir(mode=0o700)
        self.git("init", "-q", "-b", "main", cwd=self.main)
        self.git("config", "user.name", "Fixture", cwd=self.main)
        self.git("config", "user.email", "fixture@example.invalid", cwd=self.main)
        self.git("config", "commit.gpgsign", "false", cwd=self.main)
        (self.main / "module.txt").write_text("module source\n", encoding="utf-8")
        (self.main / ".gitignore").write_text(
            "AGENTS.md\nAGENTS.override.md\nAGENTS.local.md\n"
            "CLAUDE.md\nCLAUDE.local.md\nbuild/\n",
            encoding="utf-8",
        )
        self.git("add", "module.txt", ".gitignore", cwd=self.main)
        self.git("commit", "-qm", "fixture", cwd=self.main)
        self.commit = self.git("rev-parse", "HEAD", cwd=self.main)
        self.checkout = self.base / "checkout"
        self.git("worktree", "add", "-q", "-b", "qa", str(self.checkout), "main", cwd=self.main)
        self.sources = self.base / "sources"
        self.sources.mkdir(mode=0o700)
        self.module = self.sources / "module.txt"
        self.module.write_text("module source\n", encoding="utf-8")
        self.extra = self.sources / "workspace.md"
        self.extra.write_text("workspace instructions\n", encoding="utf-8")
        self.bundle = self.base / "qa-bundle"
        self.bundle.mkdir(mode=0o700)
        self.links = self.bundle / "links"
        self.links.mkdir(mode=0o700)
        self.link("0001", self.module)
        self.link("0002", self.extra)
        self.qa = self.bundle / "QA.md"
        self.qa.write_text(
            "Verified QA v1\n"
            f"Checkout: {self.checkout}\n"
            f"Commit: {self.commit}\n"
            "Review the implementation using links/0001 and links/0002.\n",
            encoding="utf-8",
        )
        self.qa.chmod(0o600)
        self.digest = verified_qa.pin(self.bundle, self.checkout, self.commit)

    def git(self, *args, cwd=None):
        return subprocess.check_output(
            ["git", "--no-optional-locks", "-C", str(cwd or self.checkout), *args],
            stderr=subprocess.DEVNULL,
        ).decode().strip()

    def link(self, name, target, text=None):
        path = self.links / name
        if path.is_symlink() or path.exists():
            path.unlink()
        path.symlink_to(
            text if text is not None else os.path.relpath(target, self.links)
        )

    def admin_dir(self):
        return Path(self.git("rev-parse", "--absolute-git-dir")).resolve()

    def common_dir(self):
        return Path(
            self.git("rev-parse", "--path-format=absolute", "--git-common-dir")
        ).resolve()

    def place(self, **changes):
        place = {
            "cwd": str(self.checkout),
            "commit": self.commit,
            "qa_bundle": str(self.bundle),
            "qa_digest": self.digest,
        }
        place.update(changes)
        return place

    def rewrite_qa(self, text, mode=0o600):
        self.qa.unlink()
        self.qa.write_text(text, encoding="utf-8")
        self.qa.chmod(mode)


class PinTests(Fixture):
    def test_pin_is_deterministic_and_binds_the_v1_layout(self):
        again = verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.assertEqual(again, self.digest)
        self.assertRegex(self.digest, r"^[0-9a-f]{64}$")
        self.assertEqual(verified_qa.require_pin(self.place()), self.digest)
        line = verified_qa.directive(self.bundle, self.digest)
        self.assertEqual(line.count("\n"), 0)
        self.assertIn(str(self.qa), line)
        self.assertIn("before reviewing", line)
        self.assertIn("read-only", line)
        self.assertIn(self.digest, line)

    def test_target_bytes_order_and_modes_change_the_pin(self):
        original = self.digest
        self.extra.write_text("changed instructions\n", encoding="utf-8")
        changed = verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.assertNotEqual(changed, original)
        self.extra.write_text("workspace instructions\n", encoding="utf-8")
        restored = verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.assertNotEqual(restored, changed)

        self.extra.chmod(0o600)
        mode_changed = verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.assertNotEqual(mode_changed, restored)
        self.extra.chmod(0o644)

        self.link("0001", self.extra)
        self.link("0002", self.module)
        swapped = verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.assertNotEqual(swapped, mode_changed)

    def test_substitution_with_same_bytes_breaks_the_owner_pin(self):
        raw = self.qa.read_bytes()
        self.rewrite_qa(raw.decode("utf-8"))
        self.assertNotEqual(verified_qa.pin(self.bundle, self.checkout, self.commit), self.digest)
        with self.assertRaises(ValueError):
            verified_qa.require_pin(self.place())

    def test_rejects_malformed_header_references_and_instruction_text(self):
        cases = [
            "Verified QA v2\n",
            f"Verified QA v1\nCheckout: {self.checkout}/\nCommit: {self.commit}\nBody\n",
            f"Verified QA v1\nCheckout: {self.checkout}\nCommit: {'a' * 40}\nBody\n",
            f"Verified QA v1\nCheckout: {self.checkout}\nCommit: {'a' * 40}\n"
            "Review links/0001 and links/0002.\n",
            f"Verified QA v1\nCheckout: {self.checkout}\nCommit: {self.commit}\n \n",
            f"Verified QA v1\nCheckout: {self.checkout}\nCommit: {self.commit}\nOnly links/0001.\n",
            f"Verified QA v1\nCheckout: {self.checkout}\nCommit: {self.commit}\n"
            + "links/0001 links/0002 links/0003\n",
        ]
        for text in cases:
            with self.subTest(text=text):
                self.rewrite_qa(text)
                with self.assertRaises(ValueError):
                    verified_qa.pin(self.bundle, self.checkout, self.commit)
                self.rewrite_qa(
                    "Verified QA v1\n"
                    f"Checkout: {self.checkout}\n"
                    f"Commit: {self.commit}\n"
                    "Review links/0001 and links/0002.\n"
                )

    def test_rejects_invalid_utf8_and_insecure_modes(self):
        self.qa.write_bytes(b"\xff\xfe")
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.rewrite_qa(
            "Verified QA v1\n"
            f"Checkout: {self.checkout}\nCommit: {self.commit}\nlinks/0001 links/0002\n"
        )
        self.qa.chmod(0o700)
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.qa.chmod(0o620)
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.qa.chmod(0o600)
        self.links.chmod(0o722)
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.links.chmod(0o700)

    def test_rejects_missing_extra_and_noncontiguous_entries(self):
        (self.bundle / "notes.txt").write_text("extra\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        (self.bundle / "notes.txt").unlink()
        (self.links / "0003").symlink_to(os.path.relpath(self.extra, self.links))
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        (self.links / "0003").unlink()
        self.link("0003", self.extra)
        (self.links / "0002").unlink()
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)

    def test_rejects_unsafe_and_chained_link_targets(self):
        self.link("0001", self.module, text="/" + str(self.module).lstrip("/"))
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.link("0001", self.module, text="../sources/./module.txt")
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.link("0001", self.qa)
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        indirect = self.sources / "indirect"
        indirect.symlink_to(self.module.name)
        self.link("0001", indirect)
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.link("0001", self.module)
        restored = verified_qa.pin(self.bundle, self.checkout, self.commit)
        self.assertRegex(restored, r"^[0-9a-f]{64}$")
        self.assertNotEqual(restored, self.digest)

    def test_rejects_bundle_inside_or_aliasing_the_checkout(self):
        with self.assertRaises(ValueError):
            verified_qa.pin(self.checkout, self.checkout, self.commit)
        inside = self.checkout / "qa-bundle"
        inside.mkdir()
        try:
            with self.assertRaises(ValueError):
                verified_qa.pin(inside, self.checkout, self.commit)
        finally:
            inside.rmdir()
        alias = self.base / "alias"
        alias.symlink_to(self.bundle)
        with self.assertRaises(ValueError):
            verified_qa.pin(alias, self.checkout, self.commit)
        with self.assertRaises(ValueError):
            verified_qa.pin(Path("relative"), self.checkout, self.commit)


class CheckoutTests(Fixture):
    def test_writer_checkout_rejects_ignored_native_overrides(self):
        for relative in ("pkg/GEMINI.md", "pkg/.gemini/settings.json",
                         "pkg/.github/hooks/pre.json", ".github/chatmodes/role.md",
                         "pkg/.VSCode/MCP.json"):
            with self.subTest(relative=relative):
                path = self.checkout / "build" / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("override")
                try:
                    with self.assertRaisesRegex(ValueError, "Ignored native"):
                        verified_qa.writer_checkout(self.checkout, self.commit)
                    with self.assertRaisesRegex(ValueError, "ignored instruction"):
                        verified_qa._swe_workspace_clean(self.checkout, timeout=15)
                finally:
                    path.unlink()
        for relative in ("build/node_modules/pkg/GEMINI.md", ".vscode/tasks.json"):
            path = self.checkout / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("ordinary data")
        verified_qa.writer_checkout(self.checkout, self.commit, allow_work_changes=True)

    def test_swe_requires_evidence_in_each_scope_and_the_pinned_manifest(self):
        workspace_commit = self.git("rev-parse", "HEAD", cwd=self.main)
        manifest = self.checkout / ".github/agentic-config.lock.json"
        manifest.parent.mkdir()
        manifest.write_text("{}\n")
        self.git("add", ".github/agentic-config.lock.json")
        self.git("commit", "-qm", "pin generated instructions")
        head = self.git("rev-parse", "HEAD")
        doc = self.bundle / "SWE.md"
        self.qa.unlink()
        doc.touch(mode=0o600)
        self.link("0001", self.main / "module.txt")
        self.link("0002", self.checkout / "module.txt")
        content = hashlib.sha256((self.checkout / "module.txt").read_bytes()).hexdigest()
        actual = hashlib.sha256(manifest.read_bytes()).hexdigest()

        def check(claim, include_project=True):
            doc.write_text(
                f"Verified SWE v1\nCheckout: {self.checkout}\nCommit: {head}\n"
                f"Workspace: {self.main}\nWorkspace-Commit: {workspace_commit}\n"
                f"Layout: materialized\nMaterialization-Source-Commit: {workspace_commit}\n"
                f"Manifest-SHA256: {claim}\nWorkspace-Guidance-Digest: {DIGEST}\n"
                f"Module-Guidance-Digest: {DIGEST}\n\n"
                f"## Workspace instruction sources ({self.main})\n"
                f"- links/0001: module.txt (sha256 {content})\n"
                f"## Project instruction sources ({self.checkout})\n"
                + (f"- links/0002: module.txt (sha256 {content})\n" if include_project else "")
            )
            digest = verified_qa.pin(self.bundle, self.checkout, head, role="SWE")
            return verified_qa.swe_metadata(self.bundle, self.checkout, head, digest)

        self.assertEqual(check(actual)["Manifest-SHA256"], actual)
        with self.subTest("manifest"), self.assertRaisesRegex(ValueError, "manifest"):
            check("0" * 64)
        (self.links / "0002").unlink()
        with self.subTest("empty project"), self.assertRaisesRegex(ValueError, "guidance"):
            check(actual, include_project=False)

    def test_clean_exact_linked_checkout_passes_and_dirty_paths_fail(self):
        anchor, clean = continuation.snapshot(self.place())
        self.assertEqual(clean, hashlib.sha256(b"").hexdigest())
        self.assertTrue(anchor)

        tracked = self.checkout / "module.txt"
        tracked.write_text("changed\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place(), allow_descendant=True)
        with self.assertRaises(ValueError):
            verified_qa.checkout(self.checkout, self.commit)
        tracked.write_text("module source\n", encoding="utf-8")
        continuation.snapshot(self.place())

    def test_linked_admin_backlink_must_point_to_exact_checkout_marker(self):
        admin = self.admin_dir()
        common = self.common_dir()
        self.assertTrue(admin.is_relative_to(common / "worktrees"))
        registration = admin / "gitdir"
        original = registration.read_bytes()
        verified_qa.checkout(self.checkout, self.commit)
        continuation.snapshot(self.place())

        old = self.base / "old-checkout"
        self.git(
            "worktree", "add", "-q", "-b", "old", str(old), "main", cwd=self.main
        )
        self.assertEqual(self.git("rev-parse", "HEAD", cwd=old), self.commit)
        registration.write_text(str(old / ".git") + "\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            verified_qa.checkout(self.checkout, self.commit)
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        registration.write_bytes(original)
        verified_qa.checkout(self.checkout, self.commit)
        continuation.snapshot(self.place())

    def test_linked_registration_failures_and_environment_overrides(self):
        admin = self.admin_dir()
        registration = admin / "gitdir"
        original = registration.read_bytes()
        marker = self.checkout / ".git"
        marker_original = marker.read_bytes()

        def rejected():
            with self.assertRaises(ValueError):
                verified_qa.checkout(self.checkout, self.commit)
            with self.assertRaises(ValueError):
                continuation.snapshot(self.place())

        for content in (
            b"",
            b"not a canonical path\n",
            b"/tmp/../tmp\n",
            b"\xff\xfe",
            b"/tmp/marker\n/extra\n",
        ):
            with self.subTest(registration=content):
                registration.write_bytes(content)
                rejected()
        registration.unlink()
        rejected()
        registration.write_bytes(original)

        real = self.base / "registration"
        real.write_bytes(original)
        registration.unlink()
        registration.symlink_to(real)
        rejected()
        registration.unlink()
        registration.write_bytes(original)

        real_marker = self.base / "marker"
        real_marker.write_bytes(marker_original)
        marker.unlink()
        marker.symlink_to(real_marker)
        rejected()
        marker.unlink()
        marker.write_bytes(marker_original)
        marker.write_text("malformed\n", encoding="utf-8")
        rejected()
        marker.write_bytes(marker_original)

        moved = admin.with_name(admin.name + "-real")
        admin.rename(moved)
        admin.symlink_to(moved)
        rejected()
        admin.unlink()
        moved.rename(admin)
        admin.rename(moved)
        rejected()
        moved.rename(admin)
        verified_qa.checkout(self.checkout, self.commit)
        continuation.snapshot(self.place())

        for env in (
            {"GIT_OBJECT_DIRECTORY": str(self.main / ".git" / "objects")},
            {"GIT_ALTERNATE_OBJECT_DIRECTORIES": str(self.main / ".git" / "objects")},
        ):
            with self.subTest(env=env), patch.dict(os.environ, env):
                rejected()

    def test_staged_untracked_and_hidden_index_changes_fail(self):
        tracked = self.checkout / "module.txt"
        tracked.write_text("staged\n", encoding="utf-8")
        self.git("add", "module.txt")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        self.git("reset", "-q", "HEAD", "--", "module.txt")
        tracked.write_text("module source\n", encoding="utf-8")
        continuation.snapshot(self.place())

        extra = self.checkout / "untracked.txt"
        extra.write_text("unrelated\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        extra.unlink()
        continuation.snapshot(self.place())

        tracked.write_text("hidden\n", encoding="utf-8")
        self.git("update-index", "--assume-unchanged", "module.txt")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        self.git("update-index", "--no-assume-unchanged", "module.txt")
        tracked.write_text("module source\n", encoding="utf-8")
        self.git("update-index", "--skip-worktree", "module.txt")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        self.git("update-index", "--no-skip-worktree", "module.txt")
        continuation.snapshot(self.place())

    def test_revision_drift_has_no_descendant_allowance_for_verified_qa(self):
        tracked = self.checkout / "module.txt"
        tracked.write_text("new commit\n", encoding="utf-8")
        self.git("add", "module.txt")
        self.git("commit", "-qm", "descendant")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place(), allow_descendant=True)
        ordinary = {"cwd": str(self.checkout), "commit": self.commit}
        self.assertIsNotNone(continuation.snapshot(ordinary, allow_descendant=True))

    def test_ignored_native_instructions_fail_but_unrelated_ignored_output_passes(self):
        names = (
            "AGENTS.md",
            "AGENTS.override.md",
            "AGENTS.local.md",
            "CLAUDE.md",
            "CLAUDE.local.md",
            "nested/AGENTS.md",
            "nested/AGENTS.override.md",
            "nested/CLAUDE.local.md",
            ".agents/skills/local/SKILL.md",
        )
        for name in names:
            with self.subTest(name=name):
                path = self.checkout / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("unqualified instruction\n", encoding="utf-8")
                try:
                    with self.assertRaises(ValueError):
                        verified_qa.checkout(self.checkout, self.commit)
                    with self.assertRaises(ValueError):
                        continuation.snapshot(self.place())
                    if name == "AGENTS.override.md":
                        ordinary = {"cwd": str(self.checkout), "commit": self.commit}
                        self.assertIsNotNone(continuation.snapshot(ordinary))
                finally:
                    path.unlink(missing_ok=True)
                    parent = path.parent
                    while parent != self.checkout and not any(parent.iterdir()):
                        parent.rmdir()
                        parent = parent.parent
        unrelated = self.checkout / "build" / "output.txt"
        unrelated.parent.mkdir()
        unrelated.write_text("build output\n", encoding="utf-8")
        try:
            verified_qa.checkout(self.checkout, self.commit)
            continuation.snapshot(self.place())
        finally:
            unrelated.unlink()
            unrelated.parent.rmdir()

    def test_submodule_ignore_all_cannot_hide_an_unrelated_edit(self):
        sub = self.base / "sub-source"
        sub.mkdir()
        self.git("init", "-q", "-b", "main", cwd=sub)
        self.git("config", "user.name", "Fixture", cwd=sub)
        self.git("config", "user.email", "fixture@example.invalid", cwd=sub)
        self.git("config", "commit.gpgsign", "false", cwd=sub)
        (sub / "file.txt").write_text("base\n", encoding="utf-8")
        self.git("add", "file.txt", cwd=sub)
        self.git("commit", "-qm", "sub", cwd=sub)
        self.git(
            "-c", "protocol.file.allow=always", "submodule", "add", "-q", str(sub), "sub"
        )
        self.git("commit", "-qm", "add submodule")
        commit = self.git("rev-parse", "HEAD")
        self.rewrite_qa(
            "Verified QA v1\n"
            f"Checkout: {self.checkout}\nCommit: {commit}\n"
            "Review links/0001 and links/0002.\n"
        )
        digest = verified_qa.pin(self.bundle, self.checkout, commit)
        place = self.place(commit=commit, qa_digest=digest)
        verified_qa.checkout(self.checkout, commit)
        continuation.snapshot(place)
        self.git("config", "submodule.sub.ignore", "all")
        (self.checkout / "sub" / "dirty.txt").write_text("dirty\n", encoding="utf-8")
        self.assertEqual(self.git("status", "--porcelain"), "")
        with self.assertRaises(ValueError):
            verified_qa.checkout(self.checkout, commit)
        with self.assertRaises(ValueError):
            continuation.snapshot(place)

    def test_rejects_plain_checkout_detached_head_and_changed_bundle(self):
        plain = self.base / "plain"
        plain.mkdir()
        self.git("init", "-q", "-b", "main", cwd=plain)
        self.git("config", "user.name", "Fixture", cwd=plain)
        self.git("config", "user.email", "fixture@example.invalid", cwd=plain)
        self.git("config", "commit.gpgsign", "false", cwd=plain)
        (plain / "module.txt").write_text("module source\n", encoding="utf-8")
        self.git("add", "module.txt", cwd=plain)
        self.git("commit", "-qm", "fixture", cwd=plain)
        plain_commit = self.git("rev-parse", "HEAD", cwd=plain)
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place(cwd=str(plain), commit=plain_commit))

        self.git("checkout", "-q", "--detach", "HEAD")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())
        self.git("checkout", "-q", "qa")

        self.extra.write_text("changed\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            continuation.snapshot(self.place())

    def test_directive_rejects_invalid_digest_and_path(self):
        for digest in ("A" * 64, "0" * 63, "z" * 64, ""):
            with self.assertRaises(ValueError):
                verified_qa.directive(self.bundle, digest)
        with self.assertRaises(ValueError):
            verified_qa.directive(Path("relative"), self.digest)
        for control in ("\n", "\r", "\t", "\x00", "\x7f", "\x85"):
            with self.subTest(control=repr(control)):
                with self.assertRaises(ValueError):
                    verified_qa.directive(Path(str(self.bundle) + control), self.digest)


class DispatchRejectionTests(Fixture):
    def setUp(self):
        super().setUp()
        env = patch.dict(os.environ, {"XDG_STATE_HOME": str(self.base / "state")})
        env.start()
        self.addCleanup(env.stop)
        os.environ.pop("PASEO_AGENT_ID", None)
        self.config = self.base / "config"
        (self.config / "orchestration").mkdir(parents=True)
        (self.config / "orchestration/orchestration.yml").write_text(
            "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
            "  key: TEST\n  resource_roots: {a: example/a}\n"
            "  fleet: orchestration/fleet.yml\n"
        )
        (self.config / "orchestration/fleet.yml").write_text("{}")
        (self.config / "orchestration/tooling.yml").write_text(
            "direct_delivery:\n"
            "  roles: {team/example/qa: QA}\n"
            "  modes: {local: default}\n"
            "  watch_bindings: [team/example/qa]\n"
        )
        self.host = self.base / "host"
        self.host.write_text("host", encoding="utf-8")
        self.binding = "team/example/qa"
        self.goal = "qa-1"
        self.title = "QA • TEST-1 • Independent verification"
        self.directive = verified_qa.directive(self.bundle, self.digest)
        self.assignment = self.base / "assignment.json"
        self.placement = self.base / "placement.json"
        self.write(
            role="QA",
            operation="independent-verification",
            brief=self.title + "\nVerify the change read-only.\n" + self.directive,
        )
        self.write_place(epic="TEST-2", task="TEST-1")
        self.sent = []
        for obj, key, call in [
            (dispatch, "_paseo", self.paseo),
            (dispatch, "_session_key", lambda *_: None),
            (dispatch, "_vacant", lambda *a, **k: None),
        ]:
            mock = patch.object(obj, key, call)
            mock.start()
            self.addCleanup(mock.stop)

    def write(self, **changes):
        fields = dict(
            goal_id=self.goal,
            role="QA",
            operation="independent-verification",
            risk="routine",
            brief=self.title + "\nVerify the change read-only.\n" + self.directive,
        )
        fields.update(changes)
        self.assignment.write_text(json.dumps(fields), encoding="utf-8")

    def write_place(self, **changes):
        place = dict(
            project_id="p",
            workspace_id="w",
            cwd=str(self.checkout),
            commit=self.commit,
            epic="TEST-2",
            task="TEST-1",
            expires_at="2099-01-01T00:00:00Z",
            qa_bundle=str(self.bundle),
            qa_digest=self.digest,
        )
        place.update(changes)
        for key in [k for k, value in place.items() if value is None]:
            del place[key]
        self.placement.write_text(json.dumps(place), encoding="utf-8")

    def paseo(self, *args):
        self.sent.append(args)
        raise AssertionError("Paseo must not be called before validation")

    def deliver(self, **kwargs):
        return dispatch.dispatch(
            self.config,
            self.host,
            self.binding,
            self.assignment,
            self.placement,
            (),
            (),
            lambda *_: None,
            watch_grant=lambda *_: "grant",
            **kwargs,
        )

    def test_rejects_wrong_role_and_operation(self):
        for changes in (
            {"role": "DEV"},
            {"operation": "behavior-test"},
        ):
            with self.subTest(changes=changes):
                self.write(**changes)
                with self.assertRaises(ValueError):
                    self.deliver(supervise=True)
                self.write()
        self.assertEqual(self.sent, [])

    def test_rejects_non_watched_and_disabled_verified_qa(self):
        with self.assertRaises(ValueError):
            self.deliver(supervise=False)
        tooling = self.config / "orchestration/tooling.yml"
        text = tooling.read_text()
        tooling.write_text(text.replace("  watch_bindings: [team/example/qa]\n", ""))
        try:
            with self.assertRaises(ValueError):
                self.deliver(supervise=True)
        finally:
            tooling.write_text(text)
        self.assertEqual(self.sent, [])

    def test_rejects_malformed_or_mixed_placement_fields_and_formal_review(self):
        cases = [
            {"qa_digest": None},
            {"qa_bundle": None},
            {"instruction_digest": self.digest},
            {"qa_digest": self.digest.upper()},
            {"qa_digest": "0" * 64},
            {"qa_bundle": str(self.base / "alias")},
        ]
        alias = self.base / "alias"
        alias.symlink_to(self.bundle)
        for changes in cases:
            with self.subTest(changes=changes):
                self.write_place(**changes)
                with self.assertRaises(ValueError):
                    self.deliver(supervise=True)
                self.write_place()
        with self.assertRaises(ValueError):
            self.deliver(supervise=True, bind_review=lambda *_: "bound", require_watch=True)
        self.assertEqual(self.sent, [])

    def test_rejects_brief_without_exact_trailing_directive(self):
        self.write(brief=self.title + "\nVerify.\n" + self.directive + "\n")
        with self.assertRaises(ValueError):
            self.deliver(supervise=True)
        self.write(brief=self.title + "\nVerify.\n" + self.directive + " extra")
        with self.assertRaises(ValueError):
            self.deliver(supervise=True)
        self.assertEqual(self.sent, [])

    def test_rejects_changed_bundle_and_checkout_before_any_effect(self):
        (self.checkout / "untracked.txt").write_text("dirty\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.deliver(supervise=True)
        (self.checkout / "untracked.txt").unlink()
        ignored = self.checkout / "AGENTS.local.md"
        ignored.write_text("unqualified\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.deliver(supervise=True)
        ignored.unlink()
        self.assertEqual(self.sent, [])

    def test_rejects_changed_bundle_before_any_effect(self):
        self.extra.write_text("changed\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.deliver(supervise=True)
        self.assertEqual(self.sent, [])


class WatchedReviewFixture(unittest.TestCase):
    """Mock provider transport with real Git and Verified QA bundle checks."""

    BINDING = "team/example/make"
    ROLE = "QA"
    EXCLUDED = ("excluded",)
    TITLE = "QA • TEST-1 • Independent verification"
    resolve = legacy.NativeRecovery.resolve
    paseo = legacy.Dispatch.paseo
    scan = legacy.NativeRecovery.scan

    def setUp(self):
        legacy.NativeRecovery.setUp(self)
        # The shared fixture mocks Git output and the watched start mocks
        # snapshots. Restore both so QA checks run against the real checkout.
        subprocess.check_output = REAL_CHECK_OUTPUT
        continuation.snapshot = REAL_SNAPSHOT
        self.git_main = self.root / "git-main"
        self.git_main.mkdir(mode=0o700)
        self.git("init", "-q", "-b", "main", cwd=self.git_main)
        self.git("config", "user.name", "Fixture", cwd=self.git_main)
        self.git("config", "user.email", "fixture@example.invalid", cwd=self.git_main)
        self.git("config", "commit.gpgsign", "false", cwd=self.git_main)
        (self.git_main / "module.txt").write_text("module\n", encoding="utf-8")
        (self.git_main / ".gitignore").write_text("AGENTS.local.md\n", encoding="utf-8")
        self.git("add", "module.txt", ".gitignore", cwd=self.git_main)
        self.git("commit", "-qm", "fixture", cwd=self.git_main)
        self.commit = self.git("rev-parse", "HEAD", cwd=self.git_main)
        self.cwd = self.root / "linked-checkout"
        self.git("worktree", "add", "-q", "-b", "qa", str(self.cwd), "main", cwd=self.git_main)
        source = self.root / "sources"
        source.mkdir(mode=0o700)
        (source / "instructions.md").write_text("review notes\n", encoding="utf-8")
        self.bundle = self.root / "qa-bundle"
        self.bundle.mkdir(mode=0o700)
        links = self.bundle / "links"
        links.mkdir(mode=0o700)
        (links / "0001").symlink_to(os.path.relpath(source / "instructions.md", links))
        qa = self.bundle / "QA.md"
        qa.write_text(
            "Verified QA v1\n"
            f"Checkout: {self.cwd}\nCommit: {self.commit}\n"
            "Read links/0001 before reviewing.\n",
            encoding="utf-8",
        )
        qa.chmod(0o600)
        self.digest = verified_qa.pin(self.bundle, self.cwd, self.commit)
        self.qa_brief = (
            self.TITLE
            + "\nVerify the change read-only.\n"
            + verified_qa.directive(self.bundle, self.digest)
        )
        self.qa_prompt = self.qa_brief + "\n\nReturn evidence."
        title = patch.object(legacy, "TITLE", self.TITLE)
        title.start()
        self.addCleanup(title.stop)
        self.assignment.write_text(
            json.dumps(
                dict(
                    goal_id=GOAL,
                    role="QA",
                    operation="independent-verification",
                    risk="routine",
                    brief=self.qa_brief,
                )
            ),
            encoding="utf-8",
        )
        self.placement.update(
            cwd=str(self.cwd),
            commit=self.commit,
            qa_bundle=str(self.bundle),
            qa_digest=self.digest,
        )
        self.place.write_text(json.dumps(self.placement), encoding="utf-8")

    def git(self, *args, cwd=None):
        return subprocess.check_output(
            ["git", "--no-optional-locks", "-C", str(cwd or self.cwd), *args],
            stderr=subprocess.DEVNULL,
        ).decode().strip()

    def guide(self, path, route, assignment, *, reserve=None):
        return dict(
            goal_id=GOAL,
            assignment_id=dispatch._sha(route["account"]),
            prompt=self.qa_prompt,
            prompt_hash=dispatch._sha(self.qa_prompt),
            level="guided",
        )

    def prepare_config(self):
        self.config = self.root / "orchestration/tooling.yml"
        self.config.write_text(
            "direct_delivery:\n"
            f"  roles: {{{self.BINDING}: {self.ROLE}}}\n"
            "  modes: {codex: auto-review, claude: auto, other: auto}\n"
            f"  watch_bindings: [{self.BINDING}]\n"
            f"  native_switch_bindings: [{self.BINDING}]\n"
        )
        self.host.write_text(
            "provider_accounts: {one: {native_alias: codex}, "
            "same-provider: {native_alias: codex}}"
        )

    def mount(self):
        self.prepare_config()
        self.reject = False
        self.session = dispatch._sha("session")
        self.pending = False
        self.sent = []
        for mock in (
            patch.object(
                dispatch.reply,
                "proof",
                lambda *args, **kwargs: dict(
                    result_sha256=dispatch._sha(args[-1][-1]["text"])
                ),
            ),
            patch.object(dispatch.reply, "wait", return_value=None),
            patch.object(
                dispatch.continuation,
                "session",
                lambda *args: (
                    None if self.pending else self.session,
                    2 if args[-1] == "probe" else 5 if args[-1] == "task" else 8,
                ),
            ),
            patch.object(dispatch, "_SWITCH_READBACK_SECONDS", 0),
        ):
            mock.start()
            self.addCleanup(mock.stop)

    def start(self):
        self.mount()

        def resume(attempt, place, title, record, *, reserve=None):
            if reserve is None:
                return dict(first=record["seq"] + 1, turn=DIGEST, session=self.session)
            reserve()
            self.reserved_id = record["resume"]["id"]
            message = dispatch.continuation.instruction(
                {"message_id": attempt["accepted_id"]}, record["nonce"]
            )
            self.sent.append(message)
            self.a["rows"].append(
                dict(type="user_message", text=message, messageId=self.reserved_id)
            )
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            self.a["rows"].append(
                dict(type="assistant_message", text="Done.", messageId="reply")
            )

        result = self._deliver(supervise=True)
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(self.sends, [self.qa_prompt])
        self.a = self.agents[-1]
        self.a["info"]["Status"] = self.a["seat"]["status"] = "error"
        self.a["rows"].extend(
            [
                dict(type="tool_call", name="Read" if self.ROLE == "AUD" else "Edit",
                     status="completed", callId="tool"),
                dict(type="assistant_message", text="[System Error] Quota exceeded"),
            ]
        )
        self.project = dispatch.guidance._config(self.root)[0]
        self.calls = []
        self.lost = False
        self.unproven = False
        self.failed = False

        def native(attempt, operation, *, reserve=None):
            step = operation["step"]
            if reserve is not None:
                self.assertEqual(step, "switch")
                confirm = reserve()
                if confirm is not None:
                    try:
                        confirm()
                    except ValueError:
                        return {"withheld": True}
            self.calls.append(step)
            intent = dict.fromkeys(
                ("history", "composed", "sourceSession", "server", "summary", "blocks"),
                DIGEST,
            )
            if step == "plan":
                return dict(intent=intent)
            if step == "proof":
                if self.unproven:
                    raise ValueError("No admitted first turn")
                return dict(
                    admission=dict(
                        marker=operation["seq"] + 1,
                        first=operation["seq"] + 2,
                        session=DIGEST,
                        turn=DIGEST,
                        composed=DIGEST,
                        destination=dict(
                            provider=self.destination,
                            model=operation["target"]["model"],
                            session=dispatch._sha("destination"),
                            turn=DIGEST,
                            blocks=DIGEST,
                        ),
                    )
                )
            state = dispatch._read_state(self.project, GOAL)
            self.assertEqual(state["phase"], "resuming")
            self.session = DIGEST
            self.a["info"].update(
                Provider=self.destination, Mode=operation["target"]["mode"], Status="idle"
            )
            self.a["seat"]["status"] = "idle"
            self.a["rows"].extend(
                [
                    dict(
                        type="provider_switch",
                        fromProvider=self.source,
                        toProvider=self.destination,
                        toModel="a/b",
                    ),
                    dict(
                        type="user_message",
                        text=operation["text"],
                        messageId=operation["messageId"],
                    ),
                    dict(type="assistant_message", text="Verified."),
                ]
            )
            if self.lost or self.failed:
                raise ValueError("lost acknowledgement")
            return dict(intent=intent)

        for mock in (
            patch.object(dispatch.continuation, "native_resume", resume),
            patch.object(dispatch.continuation, "_native", native),
        ):
            mock.start()
            self.addCleanup(mock.stop)

    def _deliver(self, **kwargs):
        return dispatch.dispatch(
            self.root,
            self.host,
            self.BINDING,
            self.assignment,
            self.place,
            (),
            self.EXCLUDED,
            lambda *_: None,
            **kwargs,
        )

    def deliver_during(self, phase, event, **kwargs):
        self.mount()
        original = dispatch._check_verified_qa
        self.fired = []
        callers = {"placing": "_dispatch", "release": "release"}

        def check(place):
            caller = sys._getframe(1).f_code.co_name
            original(place)
            if caller == callers[phase]:
                event(place)
                self.fired.append(phase)

        with patch.object(dispatch, "_check_verified_qa", check):
            return self._deliver(supervise=True, **kwargs)

    def advancing_clock(self):
        current = [datetime.now(timezone.utc)]

        class Clock(datetime):
            @classmethod
            def now(cls, tz=None):
                value = current[0]
                return value if tz is not None else value.replace(tzinfo=None)

        def advance(_place):
            current[0] = datetime(2100, 1, 1, tzinfo=timezone.utc)

        return Clock, advance

    def confirm_event(self, kind, read_at, change, *, recover=False):
        case = self.__class__()
        case.setUp()
        try:
            case.start()
            if kind == "resume":
                case.a["rows"][-1]["text"] = (
                    "[System Error] Codex app-server exited with code 1 and signal null"
                )
            resumed = []
            fired = []
            extra = [0.0]
            seen = [0]
            real_read = dispatch.continuation.snapshot
            real_clock = dispatch.time.monotonic

            def read(place, *args, **kwargs):
                evidence = real_read(place, *args, **kwargs)
                if sys._getframe(1).f_code.co_name == "confirm":
                    seen[0] += 1
                    if seen[0] == read_at and not fired:
                        fired.append(seen[0])
                        change(case, extra)
                return evidence

            def mocked_resume(attempt, place, title, record, *, reserve=None):
                if reserve is None:
                    return dict(first=record["seq"] + 1, turn=DIGEST, session=case.session)
                confirm = reserve()
                try:
                    confirm()
                except ValueError:
                    return {"withheld": True}
                resumed.append("resume")
                message = dispatch.continuation.instruction(
                    {"message_id": attempt["accepted_id"]}, record["nonce"]
                )
                case.sent.append(message)
                case.a["rows"].extend(
                    [
                        dict(
                            type="user_message",
                            text=message,
                            messageId=record["resume"]["id"],
                        ),
                        dict(type="assistant_message", text="Done.", messageId="reply"),
                    ]
                )
                case.a["info"]["Status"] = case.a["seat"]["status"] = "idle"
                return None

            patches = [
                patch.object(dispatch.continuation, "snapshot", read),
                patch.object(
                    dispatch.time, "monotonic", lambda: real_clock() + extra[0]
                ),
            ]
            if kind == "resume":
                patches.append(
                    patch.object(dispatch.continuation, "native_resume", mocked_resume)
                )
            with ExitStack() as stack:
                for item in patches:
                    stack.enter_context(item)

                def deliver():
                    try:
                        result = case._deliver(supervise=True)
                    except ValueError as error:
                        return dict(kind="error", message=str(error))
                    return dict(
                        kind="result",
                        status=result.get("status"),
                        reason=result.get("reason"),
                    )

                first = deliver()
                first_state = dispatch._read_state(case.project, GOAL, observe=True)
                captured = dict(
                    prompt=case.qa_prompt,
                    fired=list(fired),
                    first=first,
                    first_transport=len(resumed) + case.calls.count("switch"),
                    phase=first_state.get("phase"),
                    pending=(first_state.get("recovery") or {}).get("attempts", []),
                    sends=list(case.sends),
                    agents=len(case.agents),
                )
                if recover:
                    case.grant = DIGEST
                    second = deliver()
                    second_state = dispatch._read_state(case.project, GOAL, observe=True)
                    captured.update(
                        second=second,
                        final_transport=len(resumed) + case.calls.count("switch"),
                        phase2=second_state.get("phase"),
                        pending2=(second_state.get("recovery") or {}).get("attempts", []),
                        sends2=list(case.sends),
                        agents2=len(case.agents),
                    )
                return captured
        finally:
            case.doCleanups()

    def correction_event(self, event, clock=None):
        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(
                dispatch.supervision, "parent_identity", return_value=DIGEST
            ),
            patch.object(dispatch.follow, "subscribe", return_value=True),
            patch.object(dispatch, "_settled", lambda *args: None),
        ):
            self.prepare_config()
            self.reject = False
            info = dict(
                Id="12345678-0000-0000-0000-000000000099",
                Cwd=str(self.cwd),
                Name=self.TITLE,
                Archived=False,
                ParentAgentId="parent",
                PendingPermissions=[],
                Status="idle",
                Mode="auto-review",
                Thinking="high",
                Model="a/b",
                Provider="codex",
            )
            self.agents.append(
                dict(
                    seat=dict(
                        id=info["Id"],
                        labels=dict(role="QA", task="TEST-1"),
                        status="idle",
                        workspaceId="w",
                    ),
                    info=info,
                    rows=[],
                )
            )
            ready = []
            fired = []

            def native(attempt, operation, *, reserve=None):
                self.assertEqual(operation["step"], "ready")
                try:
                    reserve()()
                except ValueError:
                    return {"withheld": True}
                ready.append(operation["text"])
                raise ValueError("stop after readiness transport")

            real = dispatch._check_verified_qa

            def check(place):
                real(place)
                names, frame = set(), sys._getframe()
                while frame:
                    names.add(frame.f_code.co_name)
                    frame = frame.f_back
                if "ready_release" in names and not fired:
                    fired.append(1)
                    event()

            patches = [
                patch.object(dispatch, "_check_verified_qa", check),
                patch.object(dispatch.continuation, "_native", native),
                patch.object(dispatch, "_native", return_value=[]),
            ]
            if clock is not None:
                patches.append(patch.object(dispatch, "datetime", clock))
            with ExitStack() as stack:
                for item in patches:
                    stack.enter_context(item)
                try:
                    outcome = self._deliver(supervise=True)
                except ValueError as error:
                    outcome = str(error)
            return dict(fired=fired, ready=ready, outcome=outcome, sends=len(self.sends))


class BundleDriftChecks:
    """Inject changes after the first instruction read, before the native effect."""

    def test_route_expiring_before_placement_prevents_start(self):
        clock, advance = self.advancing_clock()
        self.placement["expires_at"] = "2101-01-01T00:00:00Z"
        self.place.write_text(json.dumps(self.placement))
        original = dispatch.direct.resolve_direct

        def shorter_route(*args, **kwargs):
            route = original(*args, **kwargs)
            route["receipt"]["body"]["selected_validity"]["valid_until"] = "2099-01-01T00:00:00Z"
            return route

        with (
            patch.object(dispatch, "datetime", clock),
            patch.object(dispatch.direct, "resolve_direct", shorter_route),
            self.assertRaisesRegex(ValueError, "checks took longer"),
        ):
            self.deliver_during("placing", advance)
        self.assertEqual(self.fired, ["placing"])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_placing_rechecks_instruction_identity_before_start(self):
        def rewrite(_place):
            source = (self.bundle / "links" / "0001").resolve(strict=True)
            source.write_bytes(source.read_bytes())

        with self.assertRaisesRegex(ValueError, "owner pin"):
            self.deliver_during("placing", rewrite)
        self.assertEqual(self.fired, ["placing"])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_release_rechecks_instruction_identity_before_work(self):
        def relink(_place):
            link = self.bundle / "links" / "0001"
            target = os.readlink(link)
            link.unlink()
            link.symlink_to(target)

        with self.assertRaisesRegex(ValueError, "owner pin"):
            self.deliver_during("release", relink)
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])

    def test_release_rechecks_checkout_before_work(self):
        def edit(_place):
            (self.cwd / "module.txt").write_text("changed during readiness")

        with self.assertRaisesRegex(ValueError, "Checkout changed"):
            self.deliver_during("release", edit)
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])


class WatchedQARecovery(BundleDriftChecks, WatchedReviewFixture):
    def test_confirm_grant_withdrawal_during_both_reads_blocks_transport(self):
        def withdraw(case, _extra):
            case.grant = None

        for kind in ("resume", "switch"):
            for read in (1, 2):
                with self.subTest(kind=kind, read=read):
                    result = self.confirm_event(kind, read, withdraw)
                    self.assertEqual(result["fired"], [read])
                    self.assertEqual(result["first_transport"], 0)
                    self.assertEqual(result["phase"], "accepted")
                    self.assertEqual(result["pending"], [])
                    self.assertEqual(result["sends"], [result["prompt"]])
                    self.assertEqual(result["agents"], 1)
                    if read == 1:
                        self.assertEqual(
                            result["first"],
                            dict(kind="error", message="Watch authorization changed."),
                        )
                    else:
                        self.assertEqual(
                            result["first"],
                            dict(
                                kind="result",
                                status="held",
                                reason="changed_before_send",
                            ),
                        )

    def test_confirm_watch_row_removal_during_both_reads_blocks_transport(self):
        def remove_watch(case, _extra):
            with dispatch.guidance._history(case.project) as db:
                db.execute("DELETE FROM supervised")

        for kind in ("resume", "switch"):
            for read in (1, 2):
                with self.subTest(kind=kind, read=read):
                    result = self.confirm_event(kind, read, remove_watch)
                    self.assertEqual(result["fired"], [read])
                    self.assertEqual(result["first_transport"], 0)
                    self.assertEqual(result["phase"], "accepted")
                    self.assertEqual(result["pending"], [])
                    self.assertEqual(result["sends"], [result["prompt"]])
                    self.assertEqual(result["agents"], 1)
                    if read == 1:
                        self.assertEqual(
                            result["first"],
                            dict(kind="error", message="Watch registration changed."),
                        )
                    else:
                        self.assertEqual(
                            result["first"],
                            dict(
                                kind="result",
                                status="held",
                                reason="changed_before_send",
                            ),
                        )

    def test_confirm_slow_read_during_both_reads_blocks_transport(self):
        def slow(_case, extra):
            extra[0] = 181.0

        for kind in ("resume", "switch"):
            for read in (1, 2):
                with self.subTest(kind=kind, read=read):
                    result = self.confirm_event(kind, read, slow)
                    self.assertEqual(result["fired"], [read])
                    self.assertEqual(result["first_transport"], 0)
                    self.assertEqual(result["phase"], "accepted")
                    self.assertEqual(result["pending"], [])
                    self.assertEqual(result["sends"], [result["prompt"]])
                    self.assertEqual(result["agents"], 1)
                    if read == 1:
                        self.assertEqual(
                            result["first"],
                            dict(kind="error", message=dispatch._SLOW_CHECKS_EXPIRED),
                        )
                    else:
                        self.assertEqual(
                            result["first"],
                            dict(
                                kind="result",
                                status="held",
                                reason="changed_before_send",
                            ),
                        )

    def test_confirm_restoration_after_withdrawal_recovers_once(self):
        def withdraw(case, _extra):
            case.grant = None

        for kind in ("resume", "switch"):
            for read in (1, 2):
                with self.subTest(kind=kind, read=read):
                    result = self.confirm_event(kind, read, withdraw, recover=True)
                    self.assertEqual(result["fired"], [read])
                    self.assertEqual(result["first_transport"], 0)
                    self.assertEqual(result["phase"], "accepted")
                    self.assertEqual(result["pending"], [])
                    self.assertEqual(result["second"]["kind"], "result")
                    self.assertEqual(result["second"]["status"], "reply_observed")
                    self.assertEqual(result["final_transport"], 1)
                    self.assertEqual(result["phase2"], "accepted")
                    self.assertTrue(
                        all("accepted_id" in item for item in result["pending2"])
                    )
                    self.assertEqual(result["sends2"], [result["prompt"]])
                    self.assertEqual(result["agents2"], 1)

    def test_qa_correction_read_rechecks_before_readiness_input(self):
        for name, expected in (
            ("grant", "Watch authorization changed."),
            ("placement", "Original assignment changed."),
            ("expiry", "Placement window expired."),
        ):
            with self.subTest(name=name):
                case = self.__class__()
                case.setUp()
                try:
                    clock = None
                    if name == "grant":

                        def event(case=case):
                            case.grant = None

                    elif name == "placement":

                        def event(case=case):
                            case.placement["task"] = "TEST-77"
                            case.place.write_text(
                                json.dumps(case.placement), encoding="utf-8"
                            )

                    else:
                        Clock, advance = case.advancing_clock()
                        clock = Clock

                        def event(advance=advance):
                            advance(None)

                    result = case.correction_event(event, clock)
                    self.assertEqual(result["fired"], [1])
                    self.assertEqual(result["ready"], [])
                    self.assertEqual(result["sends"], 0)
                    self.assertEqual(result["outcome"], expected)
                finally:
                    case.doCleanups()

    def test_placing_expiry_during_qa_check_stops_before_seat(self):
        Clock, advance = self.advancing_clock()
        with patch.object(dispatch, "datetime", Clock), self.assertRaisesRegex(
            ValueError, "^Placement window expired\\.$"
        ):
            self.deliver_during("placing", advance)
        self.assertEqual(self.fired, ["placing"])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_placing_watch_withdrawal_during_qa_check_stops_before_seat(self):
        with self.assertRaisesRegex(ValueError, "Watch authorization changed"):
            self.deliver_during("placing", lambda place: setattr(self, "grant", None))
        self.assertEqual(self.fired, ["placing"])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_placing_source_drift_during_qa_check_stops_before_seat(self):
        def drift(place):
            self.placement["task"] = "OTHER"
            self.place.write_text(json.dumps(self.placement), encoding="utf-8")

        with self.assertRaisesRegex(ValueError, "Original assignment changed"):
            self.deliver_during("placing", drift)
        self.assertEqual(self.fired, ["placing"])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_release_expiry_during_qa_check_prevents_send(self):
        Clock, advance = self.advancing_clock()
        original = dispatch.direct.resolve_direct

        def future_route(*args, **kwargs):
            route = original(*args, **kwargs)
            route["receipt"] = {
                "body": {"selected_validity": {"valid_until": "2101-01-01T00:00:00Z"}}
            }
            return route

        with (
            patch.object(dispatch, "datetime", Clock),
            patch.object(dispatch.direct, "resolve_direct", future_route),
            self.assertRaisesRegex(ValueError, "^Placement window expired\\.$"),
        ):
            self.deliver_during("release", advance)
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.sends, [])

    def test_release_fresh_input_during_qa_check_prevents_leadless_send(self):
        def fresh_input(_place):
            self.agents[-1]["rows"].append(
                dict(type="user_message", text="New input.\n", messageId="fresh")
            )

        self.assertNotIn("PASEO_AGENT_ID", os.environ)
        with self.assertRaisesRegex(ValueError, "Placement is not settled"):
            self.deliver_during("release", fresh_input)
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.sends, [])

    def test_release_slow_limit_during_qa_check_prevents_send(self):
        extra = [0.0]
        real = time.monotonic
        with patch.object(
            dispatch.time, "monotonic", lambda: real() + extra[0]
        ), self.assertRaisesRegex(ValueError, "checks took longer"):
            self.deliver_during("release", lambda place: extra.__setitem__(0, 181.0))
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])

    def test_release_watch_withdrawal_during_qa_check_prevents_send(self):
        with self.assertRaisesRegex(ValueError, "Watch authorization changed"):
            self.deliver_during("release", lambda place: setattr(self, "grant", None))
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])

    def test_release_source_drift_during_qa_check_prevents_send(self):
        def drift(place):
            self.placement["task"] = "OTHER"
            self.place.write_text(json.dumps(self.placement), encoding="utf-8")

        with self.assertRaisesRegex(ValueError, "Original assignment changed"):
            self.deliver_during("release", drift)
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])

    def test_watched_qa_start_and_interrupted_recovery_use_real_git_and_bundle(self):
        self.start()
        receipt = self._deliver(supervise=True)
        self.assertEqual(receipt["status"], "reply_observed")
        self.assertEqual(self.calls, ["plan", "switch", "proof"])
        self.assertEqual(self.sends, [self.qa_prompt])
        self.assertEqual(len(self.agents), 1)

    def test_unrelated_edit_after_acceptance_prevents_any_simulated_switch(self):
        self.start()
        (self.cwd / "unrelated.txt").write_text("unrelated edit\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            self._deliver(supervise=True)
        self.assertEqual(self.calls, [])
        self.assertEqual(self.sends, [self.qa_prompt])
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.calls, [])
        state = dispatch._read_state(self.project, GOAL)
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["recovery"]["attempts"], [])


class WatchedAuditRecovery(BundleDriftChecks, WatchedReviewFixture):
    ROLE = "AUD"
    BINDING = "team/example/audit"
    TITLE = "AUD • TEST-1 • Independent audit"

    def setUp(self):
        super().setUp()
        self.qa_place = self.placement.copy()
        self.bundle = self.root / "aud-bundle"
        self.bundle.mkdir(mode=0o700)
        links = self.bundle / "links"
        links.mkdir(mode=0o700)
        self.source_file = self.root / "sources" / "instructions.md"
        (links / "0001").symlink_to(os.path.relpath(self.source_file, links))
        doc = self.bundle / "AUD.md"
        doc.write_text(
            f"Verified AUD v1\nCheckout: {self.cwd}\nCommit: {self.commit}\n"
            "Read links/0001 before auditing.\n",
            encoding="utf-8",
        )
        doc.chmod(0o600)
        self.digest = verified_qa.pin(self.bundle, self.cwd, self.commit, role="AUD")
        self.qa_brief = (
            self.TITLE + "\nInspect the frozen evidence.\n"
            + verified_qa.directive(self.bundle, self.digest, role="AUD")
        )
        self.qa_prompt = self.qa_brief + "\n\nReturn evidence."
        self.order = dict(
            goal_id=GOAL, role="AUD", operation="evidence-audit",
            risk="routine", brief=self.qa_brief,
        )
        self.assignment.write_text(json.dumps(self.order), encoding="utf-8")
        del self.placement["qa_bundle"], self.placement["qa_digest"]
        self.placement.update(aud_bundle=str(self.bundle), aud_digest=self.digest)
        self.place.write_text(json.dumps(self.placement), encoding="utf-8")
        binding = patch.object(legacy, "BINDING", self.BINDING)
        binding.start()
        self.addCleanup(binding.stop)

    def test_audit_readonly_recovery_uses_one_assignment_and_one_work_input(self):
        self.assertIn(f"read {self.bundle / 'AUD.md'}", self.qa_brief)
        self.assertIn(f"read-only; aud_digest {self.digest}.", self.qa_brief)
        self.start()
        self.assertEqual(self._deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(self.calls, ["plan", "switch", "proof"])
        self.assertEqual(self.sends, [self.qa_prompt])
        self.assertEqual(len(self.agents), 1)

    def test_qa_and_audit_documents_are_not_interchangeable(self):
        self.assertEqual(verified_qa.require_pin(self.placement), self.digest)
        for other in (
            dict(self.placement, aud_digest=self.qa_place["qa_digest"]),
            dict(self.placement, aud_bundle=self.qa_place["qa_bundle"]),
            dict(self.qa_place, qa_bundle=str(self.bundle), qa_digest=self.digest),
            self.placement | self.qa_place,
            dict(self.placement, instruction_digest=self.digest),
            dict(self.placement, aud_digest="BAD"),
        ):
            with self.subTest(keys=list(other)), self.assertRaises(ValueError):
                continuation.snapshot(other, allow_descendant=True)
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.cwd, self.commit, role="SWE")
        doc = self.bundle / "AUD.md"
        doc.write_text(doc.read_text().replace("Verified AUD", "Verified QA"))
        with self.assertRaises(ValueError):
            verified_qa.pin(self.bundle, self.cwd, self.commit, role="AUD")

    def test_wrong_assignment_never_starts_audit(self):
        self.mount()
        for change in (
            {"role": "QA"}, {"role": "SWE"}, {"operation": "independent-verification"},
            {"operation": "audit"}, {"brief": self.qa_brief + "\nextra"},
        ):
            self.assignment.write_text(json.dumps(self.order | change))
            reason = {
                "role": "role is not enabled",
                "operation": "ordinary team",
                "brief": "exact directive",
            }[next(iter(change))]
            with self.subTest(change=tuple(change)), self.assertRaisesRegex(ValueError, reason):
                self._deliver(supervise=True)
        self.assignment.write_text(json.dumps(self.order))
        with self.assertRaises(ValueError):
            self._deliver(supervise=False)
        with self.assertRaises(ValueError):
            self._deliver(supervise=True, bind_review=lambda *_: "formal", require_watch=True)
        self.place.write_text(json.dumps(self.qa_place))
        with self.assertRaises(ValueError):
            self._deliver(supervise=True)
        self.assertEqual(self.agents, [])

    def test_ordinary_audit_requires_contributor_exclusions(self):
        self.mount()
        self.EXCLUDED = ()
        with self.assertRaisesRegex(ValueError, "contributor"):
            self._deliver(supervise=True)
        self.assertEqual(self.agents, [])

    def test_formal_slot_cannot_be_repurposed_by_using_the_aud_role(self):
        self.BINDING = "team/example/judge"
        self.mount()
        with self.assertRaisesRegex(ValueError, "ordinary team"):
            self._deliver(supervise=True)
        self.assertEqual(self.agents, [])

    def test_recovery_refuses_checkout_drift_including_a_descendant(self):
        self.start()
        (self.cwd / "module.txt").write_text("new revision")
        self.git("commit", "-qam", "new revision")
        with self.assertRaises(ValueError):
            self._deliver(supervise=True)
        self.assertEqual(self.calls, [])
        self.assertEqual(self.sends, [self.qa_prompt])

    def test_changed_source_stops_recovery_without_another_send(self):
        self.start()
        self.source_file.write_bytes(self.source_file.read_bytes())
        with self.assertRaises(ValueError):
            self._deliver(supervise=True)
        self.assertEqual(self.calls, [])
        self.assertEqual(self.sends, [self.qa_prompt])

    def test_audit_release_rechecks_the_watch_after_readiness(self):
        with self.assertRaisesRegex(ValueError, "Watch authorization changed"):
            self.deliver_during("release", lambda place: setattr(self, "grant", None))
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])

    def test_changed_native_mode_prevents_audit_recovery(self):
        self.start()
        self.a["info"]["Mode"] = "different"
        self.assertEqual(self._deliver(supervise=True)["status"], "held")
        self.assertEqual(self.sends, [self.qa_prompt])
        self.assertEqual(self.calls, [])

    def test_audit_rechecks_link_identity_before_any_input(self):
        self.mount()
        link = self.bundle / "links" / "0001"
        target = os.readlink(link)
        link.unlink()
        link.symlink_to(target)
        with self.assertRaisesRegex(ValueError, "owner pin"):
            self._deliver(supervise=True)
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_audit_release_rechecks_expiry(self):
        clock, advance = self.advancing_clock()
        with patch.object(dispatch, "datetime", clock), self.assertRaises(ValueError):
            self.deliver_during("release", advance)
        self.assertEqual(self.fired, ["release"])
        self.assertEqual(self.sends, [])


if __name__ == "__main__":
    unittest.main()

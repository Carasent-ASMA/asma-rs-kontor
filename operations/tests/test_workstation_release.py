"""Exercise the installed-state gate with disposable checkouts and real processes."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "kontor-ops.py"


@unittest.skipUnless(os.name == "posix", "workstation releases require POSIX")
class WorkstationRelease(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.env = {
            "HOME": str(self.root),
            "PATH": os.environ["PATH"],
            "GIT_CONFIG_NOSYSTEM": "1",
        }
        self.receipt = self.root / "installed receipt"
        self.receipt.write_bytes(b"previous")
        self.plugin = self.root / "plugin"
        self.plugin.write_bytes(b"bundle")
        self.effect = self.root / "effect"
        self.lock = self.root / ".local/state/kontor/workstation-release.lock"
        self.args = [sys.executable, "-B", str(SCRIPT), "workstation-release"]
        self.heads = []
        self.files = []
        for name in ("source", "catalog"):
            repo = self.root / name
            self.git("init", "-q", repo)
            self.git(
                "-C",
                repo,
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                name,
                "--allow-empty",
            )
            head = self.git("-C", repo, "rev-parse", "HEAD")
            self.heads.extend(["--head", str(repo), head])
        for file in (self.receipt, self.plugin):
            digest = hashlib.sha256(file.read_bytes()).hexdigest()
            self.files.extend(["--file", str(file), digest])
        self.command = [
            "--",
            sys.executable,
            "-c",
            "import pathlib,sys;pathlib.Path('effect').write_text(sys.argv[1])",
            "switch with spaces",
        ]

    def git(self, *args):
        return subprocess.check_output(
            ["git", *args], cwd=self.root, env=self.env, text=True
        ).strip()

    @property
    def prepared(self):
        return self.args + self.heads + self.files

    def release(self, *argv):
        return subprocess.run(
            argv or self.prepared + self.command,
            cwd=self.root,
            env=self.env,
            timeout=10,
            capture_output=True,
            text=True,
        )

    def test_forward_and_rollback_need_their_own_baselines(self):
        result = self.release()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.effect.read_text(), self.command[-1])
        self.effect.unlink()
        self.command[-1] = "rollback"
        self.plugin.write_bytes(b"new version")
        result = self.release()
        self.assertIn("installed file changed", result.stderr)
        self.assertFalse(self.effect.exists())
        self.files[-1] = hashlib.sha256(self.plugin.read_bytes()).hexdigest()
        self.assertEqual(self.release().returncode, 0)
        self.assertEqual(self.effect.read_text(), "rollback")

    def test_two_plans_must_reconcile_before_install_in_either_order(self):
        # Each command starts a separate lock owner. Both plans saw the same
        # version before the first command ran. Nothing in memory can arbitrate.
        for first, second in (("open", "trace"), ("trace", "open")):
            self.plugin.write_bytes(b"bundle")
            self.files[-1] = hashlib.sha256(self.plugin.read_bytes()).hexdigest()
            prepared = self.prepared
            def change(*features):
                return self.command[:3] + [
                    "from pathlib import Path;import sys;Path('plugin').write_text(' '.join(sys.argv[1:]))",
                    *features,
                ]
            self.assertEqual(self.release(*prepared, *change(first)).returncode, 0)
            self.assertIn("installed file changed", self.release(*prepared, *change(second)).stderr)
            self.assertEqual(self.plugin.read_text(), first)
            self.files[-1] = hashlib.sha256(self.plugin.read_bytes()).hexdigest()
            self.assertEqual(self.release(*self.prepared, *change(first, second)).returncode, 0)
            self.assertEqual(set(self.plugin.read_text().split()), {"open", "trace"})

    def test_second_checkout_must_match_the_prepared_revision(self):
        self.heads[-1] = self.heads[2]
        result = self.release()
        self.assertIn("installed checkout changed", result.stderr)
        self.assertFalse(self.effect.exists())

    def test_every_file_must_still_match(self):
        self.receipt.write_bytes(b"concurrent change")
        self.assertIn("installed file changed", self.release().stderr)
        self.assertFalse(self.effect.exists())

    def test_refuse_substituted_file_even_with_the_same_bytes(self):
        copy = self.root / "copy"
        self.plugin.rename(copy)
        self.plugin.symlink_to(copy)
        self.assertIn("installed file changed", self.release().stderr)
        self.assertFalse(self.effect.exists())

    def test_competing_release_is_refused_for_the_whole_procedure(self):
        # A second session with a still valid baseline must not enter mid-switch.
        script = (
            "import subprocess,sys; sys.exit(subprocess.call(sys.argv[1:],timeout=5))"
        )
        result = self.release(
            *self.prepared,
            "--",
            sys.executable,
            "-c",
            script,
            *self.prepared,
            *self.command,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("another workstation release", result.stderr)
        self.assertFalse(self.effect.exists())
        inode = self.lock.stat().st_ino
        self.assertEqual(self.release().returncode, 0)
        self.assertEqual(self.lock.stat().st_ino, inode)

    def test_no_execution_without_both_sets_of_preconditions(self):
        for args in [self.args + self.heads, self.args + self.files]:
            self.assertEqual(self.release(*args, *self.command).returncode, 2)
            self.assertFalse(self.effect.exists())

    def test_failed_procedure_is_reported_and_releases_the_lock(self):
        result = self.release(
            *self.prepared, "--", sys.executable, "-c", "raise SystemExit(5)"
        )
        self.assertEqual(result.returncode, 5, result.stderr)
        self.assertEqual(self.release().returncode, 0)

    def test_repository_environment_cannot_redirect_the_release(self):
        self.env["GIT_DIR"] = str(self.root / "source/.git")
        self.assertIn("repository overrides", self.release().stderr)
        self.assertFalse(self.effect.exists())

    def test_lock_must_be_a_private_regular_file(self):
        self.lock.parent.mkdir(parents=True)
        self.lock.symlink_to(self.receipt)
        self.assertNotEqual(self.release().returncode, 0)
        self.assertFalse(self.effect.exists())
        self.assertEqual(self.receipt.read_bytes(), b"previous")
        self.lock.unlink()
        self.lock.touch()
        self.lock.chmod(0o644)
        self.assertIn("private regular file", self.release().stderr)
        self.assertFalse(self.effect.exists())

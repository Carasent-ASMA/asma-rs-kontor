"""Isolated byte-preservation and native placement hook fixtures."""

import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "claude-delivery-hook.py"
GUARD = Path(
    os.environ.get(
        "KONTOR_MCP_TEST_BIN",
        SCRIPT.parents[1] / "target/debug/kontor-mcp",
    )
).resolve()
AGENT = "00000000-0000-4000-8000-000000000101"
OTHER = "00000000-0000-4000-8000-000000000102"
SESSION = "00000000-0000-4000-8000-000000000201"
WORKSPACE = "wks_fixture"
PASEO_EVENTS = (
    "UserPromptSubmit",
    "Stop",
    "StopFailure",
    "SessionEnd",
    "Notification",
)


@unittest.skipUnless(
    GUARD.is_file(), "build kontor-mcp or set KONTOR_MCP_TEST_BIN"
)
class HostHookTest(unittest.TestCase):
    """Exercise the same staged settings and command root will use."""

    def setUp(self):
        fixture = tempfile.TemporaryDirectory(prefix="claude-delivery-")
        self.addCleanup(fixture.cleanup)
        self.root = Path(fixture.name).resolve()
        self.settings = self.root / "settings.json"
        self.staged = self.root / "settings.staged.json"
        self.backup = self.root / "settings.original.json"
        self.placements = self.root / "placements"
        self.placements.mkdir(mode=0o700)
        self.active = self.placements / f"{AGENT}.json"
        dummy_git = self.root / ".git"
        dummy_git.mkdir()
        self.marker = dummy_git / "protected.fixture"
        self.guard = GUARD
        self.placement = {
            "agent_id": AGENT,
            "workspace_id": WORKSPACE,
            "provider": "claude",
            "provider_session_id": SESSION,
            "cwd": str(self.root),
            "shared_git_config": str(self.marker),
            "scope": {
                "orchestration": "paseo-direct",
                "role": "SWE",
                "epic": "EXAMPLE-1",
                "task": "EXAMPLE-2",
            },
        }
        self.environment = {
            key: value
            for key, value in os.environ.items()
            if not key.startswith(("PASEO_", "KONTOR_CLAUDE_"))
        }
        self.environment.update(
            KONTOR_CLAUDE_DELIVERY_GUARD="1",
            PASEO_AGENT_ID=AGENT,
            PASEO_WORKSPACE_ID=WORKSPACE,
            PASEO_AGENT_CWD=str(self.root),
        )

    def native_install_fixture(self):
        """Construct the exact Paseo 0.19.1-owned event entry shapes."""
        events = {
            event: [
                {
                    "matcher": "",
                    "hooks": [
                        {
                            "type": "command",
                            "command": 'if [ -n "$PASEO_TERMINAL_ID" ]; then '
                            '"${PASEO_HOOK_CLI:-paseo}" hooks claude '
                            + event
                            + "; fi",
                            "timeout": 10,
                        }
                    ],
                }
            ]
            for event in PASEO_EVENTS
        }
        events["Stop"].append({"matcher": "", "hooks": []})
        events["PreToolUse"] = [{"matcher": "Read", "hooks": []}]
        return (
            json.dumps(
                {
                    "env": {"EXAMPLE": "å"},
                    "hooks": events,
                    "permissions": {"allow": ["Read"]},
                },
                indent=3,
                ensure_ascii=False,
            )
            .replace("\n", "\r\n")
            .encode()
        )

    def stage(self, original):
        """Run staging with an exclusive output and read its reported hashes."""
        self.settings.write_bytes(original)
        self.settings.chmod(0o640)
        self.backup.write_bytes(original)
        return subprocess.run(
            [
                sys.executable,
                "-B",
                SCRIPT,
                "stage",
                "--settings",
                self.settings,
                "--out",
                self.staged,
                "--placements",
                self.placements,
                "--guard",
                self.guard,
            ],
            capture_output=True,
        )

    def replace(self, expected, replacement, new):
        """Apply the exact compare-and-replace operation."""
        return subprocess.run(
            [
                sys.executable,
                "-B",
                SCRIPT,
                "replace",
                "--settings",
                self.settings,
                "--expected",
                expected,
                "--replacement",
                replacement,
                "--replacement-hash",
                new,
            ],
            capture_output=True,
        )

    def invoke(self, command, environment, event):
        """Execute only the hook program and pass the tool input as data."""
        result = subprocess.run(
            ["/bin/sh", "-c", command],
            input=event,
            env=environment,
            capture_output=True,
            check=True,
        )
        return json.loads(result.stdout or b"{}")

    def bash_event(self, command):
        """Return a synthetic native Claude Bash request."""
        return json.dumps(
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "session_id": SESSION,
                "cwd": str(self.root),
                "permission_mode": "bypassPermissions",
                "tool_input": {"command": command},
            }
        ).encode()

    def test_install_preserves_bytes_and_rollback_refuses_drift(self):
        """Keep every Paseo hook, B-3 Stop, and pre-existing user hook."""
        original = self.native_install_fixture()
        result = self.stage(original)
        self.assertEqual(result.returncode, 0, result.stderr)
        receipt = json.loads(result.stdout)
        updated = self.staged.read_bytes()
        old, new = json.loads(original), json.loads(updated)
        entries = new["hooks"]["PreToolUse"]
        self.assertEqual(len(entries), 2)
        self.assertEqual(entries[0]["matcher"], "Bash")
        self.assertEqual(entries[1:], old["hooks"]["PreToolUse"])
        insertion = (
            json.dumps(entries[0], separators=(",", ":")).encode() + b","
        )
        self.assertEqual(updated.replace(insertion, b"", 1), original)
        self.assertEqual(self.settings.read_bytes(), original)
        self.assertEqual(
            receipt["original_sha256"], hashlib.sha256(original).hexdigest()
        )
        self.assertEqual(
            receipt["staged_sha256"], hashlib.sha256(updated).hexdigest()
        )
        applied = self.replace(
            receipt["original_sha256"], self.staged, receipt["staged_sha256"]
        )
        self.assertEqual(applied.returncode, 0, applied.stderr)
        self.assertEqual(self.settings.stat().st_mode & 0o777, 0o640)
        self.assertEqual(self.settings.read_bytes(), updated)
        self.staged.unlink()
        self.assertEqual(self.stage(updated).returncode, 0)
        self.assertEqual(self.staged.read_bytes(), updated)

        self.backup.write_bytes(original)
        self.settings.write_bytes(updated + b"\n")
        stale = self.replace(
            receipt["staged_sha256"], self.backup, receipt["original_sha256"]
        )
        self.assertNotEqual(stale.returncode, 0)
        self.assertEqual(self.settings.read_bytes(), updated + b"\n")
        self.settings.write_bytes(updated)
        restored = self.replace(
            receipt["staged_sha256"], self.backup, receipt["original_sha256"]
        )
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(self.settings.read_bytes(), original)

    def test_scope_uses_native_agent_workspace_cwd_and_claude_session(self):
        """Only an authored and matched delivery placement is affected."""
        result = self.stage(b'{"hooks":{}}\n')
        self.assertEqual(result.returncode, 0, result.stderr)
        command = json.loads(self.staged.read_bytes())["hooks"]["PreToolUse"][
            0
        ]["hooks"][0]["command"]
        target = self.bash_event(
            shlex.join(["/usr/bin/touch", str(self.marker)])
        )
        no_opt_in = dict(self.environment)
        no_opt_in.pop("KONTOR_CLAUDE_DELIVERY_GUARD")
        self.assertEqual(self.invoke(command, no_opt_in, target), {})
        self.assertEqual(
            self.invoke(
                command, {"PASEO_TERMINAL_ID": "term-fixture"}, target
            ),
            {},
        )
        missing = self.invoke(command, self.environment, target)
        self.assertEqual(
            missing["hookSpecificOutput"]["permissionDecision"], "deny"
        )
        self.active.write_text(json.dumps(self.placement))
        self.active.chmod(0o600)
        for environment, event in [
            (self.environment, b"{bad"),
            (dict(self.environment, PASEO_WORKSPACE_ID="wks_other"), target),
            (dict(self.environment, PASEO_AGENT_ID=OTHER), target),
            (dict(self.environment, PASEO_AGENT_CWD="/elsewhere"), target),
            (
                self.environment,
                target.replace(SESSION.encode(), OTHER.encode()),
            ),
        ]:
            response = self.invoke(command, environment, event)
            self.assertEqual(
                response["hookSpecificOutput"]["permissionDecisionReason"],
                "Kontor delivery placement or guard input is invalid.",
            )
        eligible = self.invoke(command, self.environment, target)
        self.assertEqual(
            eligible["hookSpecificOutput"]["permissionDecisionReason"],
            "Writing shared Git configuration is blocked.",
        )
        self.assertEqual(
            self.invoke(command, self.environment, self.bash_event("pwd")), {}
        )
        self.assertEqual(self.invoke(command, no_opt_in, b"{bad"), {})
        self.assertFalse(self.marker.exists())

    def test_stage_refuses_an_unavailable_guard_before_writing(self):
        """Stage verifies the installed protocol before emitting new settings."""
        for guard in (self.root / "missing-guard", Path("/usr/bin/false")):
            self.guard = guard
            original = b'{"hooks":{"Stop":[]}}\n'
            self.assertNotEqual(self.stage(original).returncode, 0)
            self.assertFalse(self.staged.exists())
            self.assertEqual(self.settings.read_bytes(), original)

    def test_refuses_disabled_hooks_and_ambiguous_input(self):
        """Stage a plain object and fail closed on ambiguous settings."""
        for original in [
            b'{"disableAllHooks":true}',
            b'{"hooks":[]}',
            b'{"hooks":{},"hooks":{}}',
            b'{"hooks":{"PreToolUse":null}}',
        ]:
            result = self.stage(original)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(self.staged.exists())
            self.assertEqual(self.settings.read_bytes(), original)
        for original in [
            b"{ }",
            b' {"other":true }\r\n',
            b'{"hooks":{"Stop":[] }}',
        ]:
            self.assertEqual(self.stage(original).returncode, 0)
            self.assertEqual(
                len(
                    json.loads(self.staged.read_bytes())["hooks"]["PreToolUse"]
                ),
                1,
            )
            self.staged.unlink()


if __name__ == "__main__":
    unittest.main()

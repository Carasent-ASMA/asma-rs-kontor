"""Exercise the real Stop validator through the shared direct-seat registration."""

import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest

import test_claude_delivery_hook as host_fixture
from test_claude_delivery_hook import AGENT, GUARD, SCRIPT, SESSION


@unittest.skipUnless(
    GUARD.is_file(), "build the actual kontor-mcp guard first"
)
class ComposedStopTest(unittest.TestCase):
    def setUp(self):
        self.fixture = host_fixture.HostHookTest()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        f = self.fixture
        self.original = f.native_install_fixture()
        f.settings.write_bytes(self.original)
        f.settings.chmod(0o600)
        f.active.write_text(json.dumps(f.placement))
        f.active.chmod(0o600)
        self.state = f.root / "stop-state"
        self.state.mkdir(mode=0o700)
        self.handler = SCRIPT.with_name("claude-stop-handoff-hook.py")
        evidence = tempfile.TemporaryDirectory(
            prefix="unsealed-stop-evidence-"
        )
        self.addCleanup(evidence.cleanup)
        self.evidence = Path(evidence.name).resolve()
        self.event = {
            "hook_event_name": "Stop",
            "cwd": str(f.root),
            "session_id": SESSION,
            "prompt_id": "00000000-0000-4000-8000-000000000301",
            "stop_hook_active": False,
            "last_assistant_message": f"Evidence: `{self.evidence}`",
        }

    def stage(self, source=None, output=None, handler=None):
        f = self.fixture
        return subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "stage",
                "--settings",
                str(source or f.settings),
                "--out",
                str(output or f.staged),
                "--placements",
                str(f.placements),
                "--guard",
                str(GUARD),
                "--stop-handler",
                str(handler or self.handler),
                "--stop-state-root",
                str(self.state),
            ],
            capture_output=True,
            text=True,
            timeout=15,
        )

    def command(self, event="Stop"):
        result = self.stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        entries = json.loads(self.fixture.staged.read_bytes())["hooks"][event]
        marker = (
            "stop-handoff --placements"
            if event == "Stop"
            else "pre-tool-use --placements"
        )
        return next(
            h["command"]
            for e in entries
            for h in e["hooks"]
            if marker in h.get("command", "")
        )

    def invoke(self, command, event=None, environment=None):
        result = subprocess.run(
            ["/bin/sh", "-c", command],
            input=json.dumps(event or self.event),
            env=self.fixture.environment
            if environment is None
            else environment,
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout or "{}")

    def test_combined_settings_preserve_bytes_and_are_idempotent(self):
        self.command()
        f = self.fixture
        staged = f.staged.read_bytes()
        restored = staged
        hooks = json.loads(staged)["hooks"]
        for event, marker in (
            ("Stop", "stop-handoff --placements"),
            ("PreToolUse", "pre-tool-use --placements"),
        ):
            entries = [
                e
                for e in hooks[event]
                if any(marker in h.get("command", "") for h in e["hooks"])
            ]
            self.assertEqual(len(entries), 1)
            insertion = (
                json.dumps(entries[0], separators=(",", ":")).encode() + b","
            )
            self.assertEqual(restored.count(insertion), 1)
            restored = restored.replace(insertion, b"", 1)
        self.assertEqual(restored, self.original)
        again = f.root / "again.json"
        result = self.stage(source=f.staged, output=again)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(again.read_bytes(), staged)

    def test_one_block_then_second_stop_and_clean_prompt(self):
        command = self.command()
        self.assertEqual(self.invoke(command)["decision"], "block")
        self.assertEqual(
            self.invoke(command), {}
        )  # persisted cap without runtime flag
        second = dict(self.event, stop_hook_active=True)
        self.assertEqual(self.invoke(command, second), {})
        clean = dict(
            self.event,
            prompt_id="00000000-0000-4000-8000-000000000302",
            last_assistant_message="Focused tests passed.",
        )
        self.assertEqual(self.invoke(command, clean), {})
        receipt = self.state / AGENT / "stop-handoff.jsonl"
        records = [
            json.loads(line) for line in receipt.read_text().splitlines()
        ]
        self.assertEqual(
            [r["decision"] for r in records],
            ["block", "allow", "allow", "allow"],
        )
        self.assertNotIn(
            self.event["last_assistant_message"], receipt.read_text()
        )
        self.assertEqual(
            len(list((self.state / AGENT / "blocked").iterdir())), 1
        )

    def test_settings_without_existing_hook_arrays(self):
        for index, original in enumerate(
            ({}, {"hooks": {}}, {"hooks": {"Stop": []}})
        ):
            with self.subTest(original=original):
                self.fixture.settings.write_text(json.dumps(original))
                out = self.fixture.root / f"new-arrays-{index}.json"
                result = self.stage(output=out)
                self.assertEqual(result.returncode, 0, result.stderr)
                hooks = json.loads(out.read_bytes())["hooks"]
                self.assertEqual(set(hooks), {"PreToolUse", "Stop"})
                self.assertEqual(len(hooks["Stop"]), 1)
                self.assertEqual(len(hooks["PreToolUse"]), 1)

    def test_other_session_in_same_checkout_and_unadmitted_launch_write_nothing(
        self,
    ):
        command = self.command()
        other = dict(
            self.event, session_id="00000000-0000-4000-8000-000000000202"
        )
        self.assertEqual(self.invoke(command, other), {})
        for key, value in (
            ("KONTOR_CLAUDE_DELIVERY_GUARD", "0"),
            ("PASEO_AGENT_ID", "00000000-0000-4000-8000-000000000102"),
            ("PASEO_WORKSPACE_ID", "wks_other"),
        ):
            environment = dict(self.fixture.environment, **{key: value})
            self.assertEqual(self.invoke(command, environment=environment), {})
        self.assertEqual(list(self.state.iterdir()), [])

    def test_handler_failure_and_unusable_state_never_block(self):
        command = self.command()
        self.state.chmod(0o755)
        self.assertEqual(self.invoke(command), {})
        self.state.chmod(0o700)
        broken = self.fixture.root / "broken.py"
        broken.write_text("raise SystemExit(2)\n")
        command = command.replace(
            shlex.quote(str(self.handler)), shlex.quote(str(broken))
        )
        self.assertEqual(self.invoke(command), {})
        self.assertFalse((self.state / AGENT / "stop-handoff.jsonl").exists())

    def test_incompatible_stop_companion_refuses_staging(self):
        broken = self.fixture.root / "always-allow.py"
        broken.write_text("print('{}')\n")
        result = self.stage(handler=broken)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("did not block", result.stderr)
        self.assertFalse(self.fixture.staged.exists())
        self.assertEqual(self.fixture.settings.read_bytes(), self.original)

    def test_bash_guard_still_defers_benign_and_denies_protected_write(self):
        command = self.command("PreToolUse")
        event = dict(
            self.event,
            hook_event_name="PreToolUse",
            tool_name="Bash",
            tool_input={"command": "pwd"},
        )
        self.assertEqual(self.invoke(command, event), {})
        event["tool_input"]["command"] = f"touch {self.fixture.marker}"
        result = self.invoke(command, event)
        self.assertEqual(
            result["hookSpecificOutput"]["permissionDecision"], "deny"
        )
        self.assertFalse(self.fixture.marker.exists())


if __name__ == "__main__":
    unittest.main()

"""Tests for operations/scripts/macos-priority-check.py.

Every case feeds recorded ``ps`` text, so the tests do not depend on the
programs running on this Mac.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import unittest
from pathlib import Path
from typing import Callable, Sequence

SCRIPT = (
    Path(__file__).resolve().parents[1] / "scripts" / "macos-priority-check.py"
)
spec = importlib.util.spec_from_file_location("macos_priority_check", SCRIPT)
assert spec is not None and spec.loader is not None
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

Sample = tuple[str, str]
Entry = tuple[int, int, str, str]


def ps_text(entries: list[Entry]) -> Sample:
    comm_lines = "".join(
        f"{pid:5d} {priority:3d} {program}\n"
        for pid, priority, program, _command in entries
    )
    command_lines = "".join(
        f"{pid:5d} {command}\n" for pid, _priority, _program, command in entries
    )
    return comm_lines, command_lines


def process_list(
    *,
    paseo: int = 31,
    kontord: int = 31,
    opencode: int = 31,
    sccache: int = 31,
) -> list[Entry]:
    return [
        (
            101,
            paseo,
            "node",
            "node --disable-warning=DEP0040 /opt/paseo/bin/paseo daemon run "
            "--home /opt/paseo/state",
        ),
        (102, paseo, "Paseo Supervisor", "Paseo Supervisor"),
        (103, paseo, "Paseo Daemon", "Paseo Daemon"),
        (
            201,
            kontord,
            "/opt/kontor/bin/kontor-daemon",
            "/opt/kontor/bin/kontor-daemon --state-root /opt/kontor/state --port 7717",
        ),
        (
            301,
            opencode,
            "/opt/opencode/bin/opencode",
            "/opt/opencode/bin/opencode serve --service",
        ),
        (401, sccache, "/opt/homebrew/bin/sccache", "/opt/homebrew/bin/sccache"),
        # Programs that look similar but are not one of the four checked programs.
        (
            501,
            47,
            "/Applications/Paseo.app/Contents/MacOS/Paseo",
            "/Applications/Paseo.app/Contents/MacOS/Paseo",
        ),
        (
            502,
            18,
            "/Applications/Paseo.app/Contents/Frameworks/Paseo Helper (Renderer).app/"
            "Contents/MacOS/Paseo Helper (Renderer)",
            "/Applications/Paseo.app/Contents/Frameworks/Paseo Helper (Renderer).app/"
            "Contents/MacOS/Paseo Helper (Renderer) --type=renderer",
        ),
        (
            402,
            20,
            "/opt/homebrew/bin/sccache",
            "/opt/homebrew/bin/sccache /opt/rust/bin/rustc --crate-name demo",
        ),
        (
            302,
            31,
            "/opt/opencode/bin/opencode-pty",
            "/opt/opencode/bin/opencode-pty --serve",
        ),
        (
            202,
            31,
            "/opt/kontor/bin/kontor-mcp",
            "/opt/kontor/bin/kontor-mcp --state-root /opt/kontor/state",
        ),
    ]


def without_sccache_server() -> list[Entry]:
    return [entry for entry in process_list() if entry[0] != 401]


def run_check(
    sampler: Callable[[float], Sample],
    system_name: str = "Darwin",
    argv: Sequence[str] = (),
) -> tuple[int, str, str]:
    stdout = io.StringIO()
    stderr = io.StringIO()
    with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
        code = check.main(
            argv,
            system_name=system_name,
            sampler=sampler,
            delay=0,
        )
    return code, stdout.getvalue(), stderr.getvalue()


def repeated(sample: Sample) -> Callable[[float], Sample]:
    return lambda _timeout: sample


class PriorityCheckTests(unittest.TestCase):
    def test_all_normal_reports_normal_and_exits_zero(self) -> None:
        code, out, err = run_check(repeated(ps_text(process_list())))
        self.assertEqual(code, 0)
        self.assertEqual(err, "")
        for program in ("Paseo", "kontord", "OpenCode", "sccache"):
            self.assertIn(f"{program}: normal. Nothing to do.", out)
        for leaked in ("--state-root", "/opt/", "7717", "rustc"):
            self.assertNotIn(leaked, out)

    def test_a_slowed_program_reports_slowed_and_exits_one(self) -> None:
        code, out, err = run_check(repeated(ps_text(process_list(kontord=20))))
        self.assertEqual(code, 1)
        self.assertEqual(err, "")
        self.assertIn("kontord: slowed down by macOS.", out)
        self.assertIn("optional", out)
        self.assertIn("the guide shows how", out)
        self.assertNotIn("restart the job", out)
        self.assertIn("Paseo: normal.", out)
        self.assertIn("OpenCode: normal.", out)
        self.assertIn("sccache: normal.", out)

    def test_one_low_reading_among_normal_ones_uses_the_highest(self) -> None:
        readings = [ps_text(process_list(paseo=20))] + [
            ps_text(process_list(paseo=31)) for _ in range(4)
        ]
        iterator = iter(readings)
        code, out, err = run_check(lambda _timeout: next(iterator))
        self.assertEqual(code, 0)
        self.assertEqual(err, "")
        self.assertIn("Paseo: normal.", out)

    def test_one_failed_reading_among_good_ones_uses_the_good_ones(self) -> None:
        calls = 0

        def sampler(_timeout: float) -> Sample:
            nonlocal calls
            calls += 1
            if calls == 3:
                raise OSError("ps timed out")
            return ps_text(process_list())

        code, out, err = run_check(sampler)
        self.assertEqual(code, 0)
        self.assertEqual(err, "")
        self.assertEqual(calls, check.READINGS)
        for program in ("Paseo", "kontord", "OpenCode", "sccache"):
            self.assertIn(f"{program}: normal.", out)

    def test_not_running_is_reported_and_not_confused_with_a_wrapper(self) -> None:
        code, out, err = run_check(repeated(ps_text(without_sccache_server())))
        self.assertEqual(code, 0)
        self.assertEqual(err, "")
        self.assertIn("sccache: not running.", out)
        for program in ("Paseo", "kontord", "OpenCode"):
            self.assertIn(f"{program}: normal.", out)

    def test_programs_under_a_folder_with_a_space_are_slowed(self) -> None:
        cases = [
            (
                "Paseo script path",
                "Paseo",
                (
                    101,
                    20,
                    "node",
                    "node --disable-warning=DEP0040 /opt/My Apps/paseo daemon run "
                    "--home /opt/My Apps/state",
                ),
            ),
            (
                "Paseo node path",
                "Paseo",
                (
                    102,
                    20,
                    "/opt/My Apps/node",
                    "/opt/My Apps/node --disable-warning=DEP0040 "
                    "/opt/My Apps/paseo daemon run --home /opt/My Apps/state",
                ),
            ),
            (
                "kontord",
                "kontord",
                (
                    201,
                    20,
                    "/opt/My Apps/kontor/bin/kontor-daemon",
                    "/opt/My Apps/kontor/bin/kontor-daemon --state-root /opt/My Apps/state",
                ),
            ),
            (
                "OpenCode",
                "OpenCode",
                (
                    301,
                    20,
                    "/opt/My Apps/opencode/bin/opencode",
                    "/opt/My Apps/opencode/bin/opencode serve --service",
                ),
            ),
            (
                "sccache",
                "sccache",
                (
                    401,
                    20,
                    "/opt/My Apps/sccache/bin/sccache",
                    "/opt/My Apps/sccache/bin/sccache",
                ),
            ),
        ]
        for label, program, entry in cases:
            with self.subTest(case=label):
                code, out, err = run_check(repeated(ps_text([entry])))
                self.assertEqual(code, 1)
                self.assertEqual(err, "")
                self.assertIn(f"{program}: slowed down by macOS.", out)

    def test_a_shell_mentioning_the_commands_does_not_count(self) -> None:
        entries = process_list() + [
            (
                901,
                20,
                "/bin/zsh",
                "/bin/zsh -c /opt/My Apps/bin/opencode serve --service "
                "/opt/My Apps/bin/kontor-daemon /opt/My Apps/bin/sccache "
                "/opt/My Apps/paseo daemon run",
            ),
            (902, 20, "/bin/sh", "/bin/sh -c opencode serve --service"),
            (903, 20, "bash", "bash -c sccache --stop-server"),
        ]
        code, out, err = run_check(repeated(ps_text(entries)))
        self.assertEqual(code, 0)
        self.assertEqual(err, "")
        for program in ("Paseo", "kontord", "OpenCode", "sccache"):
            self.assertIn(f"{program}: normal.", out)

    def test_unreadable_line_inside_otherwise_good_output_exits_two(self) -> None:
        comm_text, command_text = ps_text(process_list())
        samples = [
            (comm_text + "12 x /bin/true\n", command_text),
            (comm_text, command_text + "not a process line\n"),
        ]
        for sample in samples:
            with self.subTest(sample=sample[0][-20:] + sample[1][-20:]):
                code, out, err = run_check(repeated(sample))
                self.assertEqual(code, 2)
                self.assertEqual(out, "")
                self.assertIn("Could not check", err)

    def test_unreadable_output_exits_two(self) -> None:
        for sample in (
            ("", ""),
            ("not a process list\n", "not a process list\n"),
            ("12 x /bin/true\n", ""),
        ):
            with self.subTest(sample=sample):
                code, out, err = run_check(repeated(sample))
                self.assertEqual(code, 2)
                self.assertEqual(out, "")
                self.assertIn("Could not check", err)
                self.assertNotIn("not a process list", err)

        def failing(_timeout: float) -> Sample:
            raise OSError("ps unavailable")

        code, out, err = run_check(failing)
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("Could not check", err)
        self.assertNotIn("ps unavailable", err)

    def test_unknown_argument_exits_two(self) -> None:
        code, out, err = run_check(
            repeated(ps_text(process_list())), argv=["extra"]
        )
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("takes no arguments", err)

    def test_another_system_exits_two(self) -> None:
        code, out, err = run_check(
            repeated(ps_text(process_list())), system_name="Linux"
        )
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("only on macOS", err)


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Check whether macOS is slowing down Paseo and its helper programs.

Read-only and macOS only. The check reads process priorities with ``ps`` up to
five times and uses the highest reading for each process. A launchd job without
``ProcessType`` gets light resource limits and its programs run with priority
20; ``ProcessType Interactive`` gives the normal priority 31. A Background job
shows 4. Under heavy load a program can show a lower number for a moment, so
the highest of several readings is used.

Each ``ps`` call gets up to 2.5 seconds and the whole check stays within nine
seconds. A failed reading is skipped and the readings that succeeded are used;
the check reports that it could not check only when no reading succeeds.

Programs are found by their ``ps`` program name and the arguments after it, so
paths with spaces work and a shell that only mentions a command does not
count. Output never contains command arguments, user names, paths or
environment values.

Exit codes: 0 nothing is slowed, 1 something is slowed, 2 the check could not
run (including on another system).
"""

from __future__ import annotations

import platform
import re
import subprocess
import sys
import time
from typing import Callable, NamedTuple, Sequence

READINGS = 5
READ_INTERVAL_SECONDS = 0.05
PS_TIMEOUT_SECONDS = 2.5
CHECK_BUDGET_SECONDS = 9.0
SLOWED_BELOW = 25
PS_COMM_ARGV = ("/bin/ps", "-axww", "-o", "pid=,pri=,comm=")
PS_COMMAND_ARGV = ("/bin/ps", "-axww", "-o", "pid=,command=")

NORMAL = "normal"
SLOWED = "slowed down by macOS"
NOT_RUNNING = "not running"

PROGRAM_ORDER = ("Paseo", "kontord", "OpenCode", "sccache")

_ADVICE = {
    ("Paseo", NORMAL): "Nothing to do.",
    ("Paseo", SLOWED): (
        "Follow the guide to repair Paseo and restart the Mac; save your work first."
    ),
    ("Paseo", NOT_RUNNING): "Start Paseo when you need it.",
    ("kontord", NORMAL): "Nothing to do.",
    ("kontord", SLOWED): (
        "kontord uses little processor time, so repairing it is optional; the "
        "guide shows how."
    ),
    ("kontord", NOT_RUNNING): "Start it when you need governed work.",
    ("OpenCode", NORMAL): "Nothing to do.",
    ("OpenCode", SLOWED): (
        "After the repair, run opencode service restart from Terminal; it "
        "keeps the address and password."
    ),
    ("OpenCode", NOT_RUNNING): "Start it when you need it.",
    ("sccache", NORMAL): "Nothing to do.",
    ("sccache", SLOWED): (
        "When no builds are running, run sccache --stop-server from Terminal; "
        "the next build starts a new server."
    ),
    ("sccache", NOT_RUNNING): "The next build starts it when needed.",
}

_COMM_LINE = re.compile(r"^\s*(\d+)\s+(-?\d+)\s+(\S.*)$")
_COMMAND_LINE = re.compile(r"^\s*(\d+)\s+(\S.*)$")
_PASEO_NODE = re.compile(r"(?:^|\s)(?:[^ \t]*/)?paseo daemon run(?:\s|$)")


class CheckUnavailable(Exception):
    """The check could not read what it needs."""


class Process(NamedTuple):
    pid: int
    priority: int
    program: str
    command: str


class Service(NamedTuple):
    name: str
    status: str
    advice: str


def _name(path: str) -> str:
    return path.rsplit("/", 1)[-1]


def _arguments(command: str, program: str) -> str | None:
    command = command.rstrip()
    program = program.rstrip()
    if command == program:
        return ""
    if command.startswith(program + " "):
        return command[len(program) + 1 :]
    return None


def identify_program(program: str, command: str) -> str | None:
    """Name the program a process belongs to, or None."""
    program = program.rstrip()
    command = command.rstrip()
    if program in {"Paseo Daemon", "Paseo Supervisor"}:
        return "Paseo"
    name = _name(program)
    if name == "kontor-daemon":
        return "kontord"
    if name == "sccache":
        return "sccache" if command == program else None
    args = _arguments(command, program)
    if args is None:
        return None
    if name == "opencode" and (args == "serve" or args.startswith("serve ")):
        return "OpenCode"
    if name == "paseo" and (args == "daemon run" or args.startswith("daemon run ")):
        return "Paseo"
    if name in {"node", "bun"} and _PASEO_NODE.search(args):
        return "Paseo"
    return None


def parse_processes(comm_text: str, command_text: str) -> list[Process]:
    """Pair recorded ``ps`` program names with commands; refuse bad lines."""
    if not isinstance(comm_text, str) or not isinstance(command_text, str):
        raise CheckUnavailable
    commands: dict[int, str] = {}
    for line in command_text.splitlines():
        if not line.strip():
            continue
        match = _COMMAND_LINE.match(line)
        if match is None:
            raise CheckUnavailable
        commands[int(match.group(1))] = match.group(2).rstrip()
    processes = []
    for line in comm_text.splitlines():
        if not line.strip():
            continue
        match = _COMM_LINE.match(line)
        if match is None:
            raise CheckUnavailable
        pid = int(match.group(1))
        command = commands.get(pid)
        if command is None:
            continue
        processes.append(
            Process(pid, int(match.group(2)), match.group(3).rstrip(), command)
        )
    if not processes:
        raise CheckUnavailable
    return processes


def _run_ps(argv: Sequence[str], timeout: float) -> str:
    try:
        result = subprocess.run(
            list(argv),
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise CheckUnavailable from error
    if result.returncode != 0:
        raise CheckUnavailable
    return result.stdout


def sample_processes(timeout: float = PS_TIMEOUT_SECONDS) -> tuple[str, str]:
    """Read program names and commands once each, without writing anything."""
    deadline = time.monotonic() + timeout
    comm = _run_ps(PS_COMM_ARGV, max(0.01, deadline - time.monotonic()))
    command = _run_ps(PS_COMMAND_ARGV, max(0.01, deadline - time.monotonic()))
    return comm, command


def evaluate(
    sampler: Callable[[float], tuple[str, str]] | None = None,
    *,
    readings: int = READINGS,
    delay: float = READ_INTERVAL_SECONDS,
    sleep: Callable[[float], None] = time.sleep,
    now: Callable[[], float] = time.monotonic,
) -> list[Service]:
    """Read priorities several times, then report one status per program."""
    sampler = sampler or sample_processes
    names: dict[int, str] = {}
    highest: dict[int, int] = {}
    succeeded = 0
    deadline = now() + CHECK_BUDGET_SECONDS
    for index in range(readings):
        if index:
            remaining = deadline - now()
            if remaining <= 0:
                break
            if delay > 0:
                if remaining <= delay:
                    break
                sleep(delay)
        remaining = deadline - now()
        if remaining <= 0:
            break
        timeout = min(PS_TIMEOUT_SECONDS, remaining)
        try:
            text = sampler(timeout)
            processes = parse_processes(*text)
        except Exception:
            continue
        succeeded += 1
        for process in processes:
            program = identify_program(process.program, process.command)
            if program is None:
                continue
            previous = highest.get(process.pid)
            if previous is None or process.priority > previous:
                highest[process.pid] = process.priority
            names[process.pid] = program
    if succeeded == 0:
        raise CheckUnavailable

    results = []
    for program in PROGRAM_ORDER:
        pids = [pid for pid, name in names.items() if name == program]
        if not pids:
            status = NOT_RUNNING
        elif any(highest[pid] < SLOWED_BELOW for pid in pids):
            status = SLOWED
        else:
            status = NORMAL
        results.append(Service(program, status, _ADVICE[(program, status)]))
    return results


def render(results: Sequence[Service]) -> str:
    return "\n".join(
        f"{result.name}: {result.status}. {result.advice}" for result in results
    )


def exit_code(results: Sequence[Service]) -> int:
    return 1 if any(result.status == SLOWED for result in results) else 0


def main(
    argv: Sequence[str] | None = None,
    *,
    system_name: str | None = None,
    sampler: Callable[[float], tuple[str, str]] | None = None,
    readings: int = READINGS,
    delay: float = READ_INTERVAL_SECONDS,
    sleep: Callable[[float], None] = time.sleep,
) -> int:
    if argv:
        print("Could not check: this command takes no arguments.", file=sys.stderr)
        return 2
    system = platform.system() if system_name is None else system_name
    if system != "Darwin":
        print("Could not check: this check runs only on macOS.", file=sys.stderr)
        return 2
    try:
        results = evaluate(
            sampler,
            readings=readings,
            delay=delay,
            sleep=sleep,
        )
    except CheckUnavailable:
        print("Could not check: the process list could not be read.", file=sys.stderr)
        return 2
    print(render(results))
    return exit_code(results)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

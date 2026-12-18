#!/usr/bin/env python3
"""Stage and run the Paseo-direct Claude delivery hook in user settings."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import stat
import subprocess
import sys
import tempfile
from typing import Any
from uuid import UUID

MARKER = "pre-tool-use --placements"
STOP_MARKER = "stop-handoff --placements"
MAX_INPUT = 1024 * 1024
OPT_IN = "KONTOR_CLAUDE_DELIVERY_GUARD"


def unique_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Refuse ambiguous JSON objects."""
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def object_json(raw: bytes) -> dict[str, Any]:
    """Decode a strict JSON object."""
    value = json.loads(raw, object_pairs_hook=unique_object)
    if not isinstance(value, dict):
        raise ValueError("expected a JSON object")
    return value


def member_position(text: str, start: int, key: str) -> tuple[int, bool]:
    """Find a member's value or the object's closing brace for insertion."""
    decoder = json.JSONDecoder()
    position = start + 1
    while True:
        position += len(text[position:]) - len(text[position:].lstrip())
        if text[position] == "}":
            return position, False
        name, end = decoder.raw_decode(text, position)
        value = text.index(":", end) + 1
        value += len(text[value:]) - len(text[value:].lstrip())
        if name == key:
            return value, True
        _, end = decoder.raw_decode(text, value)
        position = end + len(text[end:]) - len(text[end:].lstrip())
        if text[position] == ",":
            position += 1


def render_settings(
    original: bytes, command: str, event: str = "PreToolUse"
) -> bytes:
    """Insert exactly one Kontor entry while retaining all original bytes."""
    if event not in ("PreToolUse", "Stop"):
        raise ValueError("unsupported delivery hook event")
    document = object_json(original)
    if document.get("disableAllHooks", False) is not False:
        raise ValueError("Claude settings disable hooks")
    hooks = document.get("hooks", {})
    if not isinstance(hooks, dict):
        raise ValueError("Claude hooks must be an object")
    existing = hooks.get(event, [])
    if not isinstance(existing, list):
        raise ValueError(f"Claude {event} must be an array")
    entry = {
        "matcher": "Bash" if event == "PreToolUse" else "",
        "hooks": [{"type": "command", "command": command, "timeout": 10}],
    }
    owned = [
        item
        for item in existing
        if isinstance(item, dict)
        and isinstance(item.get("hooks"), list)
        and any(
            isinstance(hook, dict)
            and isinstance(hook.get("command"), str)
            and (MARKER if event == "PreToolUse" else STOP_MARKER)
            in hook["command"]
            for hook in item["hooks"]
        )
    ]
    if owned:
        if owned == [entry]:
            return original
        raise ValueError("existing Kontor entry differs; roll it back first")

    text = original.decode("utf-8")
    start = len(text) - len(text.lstrip())
    position, has_hooks = member_position(text, start, "hooks")
    encoded = json.dumps(entry, separators=(",", ":"))
    if has_hooks:
        position, has_pre = member_position(text, position, event)
        if has_pre:
            insertion = encoded + ("," if existing else "")
            position += 1
        else:
            insertion = (
                ("," if hooks else "")
                + json.dumps(event)
                + ":["
                + encoded
                + "]"
            )
    else:
        insertion = (
            ("," if document else "")
            + '"hooks":{'
            + json.dumps(event)
            + ":["
            + encoded
            + "]}"
        )
    return (text[:position] + insertion + text[position:]).encode("utf-8")


def regular_file(path: Path) -> tuple[bytes, os.stat_result]:
    """Read an existing regular file without following a final symlink."""
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        metadata = os.fstat(stream.fileno())
        if not stat.S_ISREG(metadata.st_mode):
            raise ValueError("expected a regular file")
        return stream.read(), metadata


def digest(data: bytes) -> str:
    """Return the exact-file SHA-256."""
    return hashlib.sha256(data).hexdigest()


def replace_settings(
    settings: Path,
    expected: str,
    replacement: Path,
    replacement_hash: str,
) -> None:
    """Atomically replace a settings file that still matches its snapshot."""
    staged, _ = regular_file(replacement)
    current, metadata = regular_file(settings)
    if metadata.st_uid != os.getuid():
        raise ValueError("run as the Claude settings owner")
    if digest(staged) != replacement_hash or digest(current) != expected:
        raise ValueError("replacement or existing settings hash changed")
    object_json(staged)
    with tempfile.NamedTemporaryFile(dir=settings.parent, delete=False) as out:
        temporary = Path(out.name)
        try:
            os.fchmod(out.fileno(), stat.S_IMODE(metadata.st_mode))
            out.write(staged)
            out.flush()
            os.fsync(out.fileno())
            latest, info = regular_file(settings)
            original_identity = metadata.st_dev, metadata.st_ino
            if (
                info.st_dev,
                info.st_ino,
            ) != original_identity or latest != current:
                raise ValueError("existing settings changed while staging")
            os.replace(temporary, settings)
        finally:
            temporary.unlink(missing_ok=True)


def absolute(path: str) -> Path:
    """Parse an absolute local path."""
    value = Path(path)
    if not value.is_absolute():
        raise argparse.ArgumentTypeError("expected an absolute path")
    return value


def deny(reason: str) -> dict[str, Any]:
    """Build the Claude Bash refusal protocol response."""
    return {
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    }


def placement_id(value: str) -> bool:
    """Accept canonical stable Paseo agent IDs only."""
    try:
        return str(UUID(value)) == value
    except ValueError:
        return False


def admitted_placement(
    directory: Path,
    environment: dict[str, str],
) -> dict[str, Any] | None:
    """Resolve an operator-armed placement by the native Paseo identity."""
    if environment.get(OPT_IN) != "1":
        return None
    agent = environment.get("PASEO_AGENT_ID", "")
    if not placement_id(agent):
        raise ValueError("missing native Paseo agent identity")
    raw, metadata = regular_file(directory / f"{agent}.json")
    if metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
        raise ValueError("placement file must be private to the operator")
    placement = object_json(raw)
    scope = placement.get("scope")
    if (
        placement.get("agent_id") != agent
        or placement.get("provider") != "claude"
        or not isinstance(scope, dict)
        or scope.get("orchestration") != "paseo-direct"
        or scope.get("role") != "SWE"
        or any(
            not re.fullmatch(r"[A-Z][A-Z0-9]*-[0-9]+", str(scope.get(key)))
            for key in ("epic", "task")
        )
        or not isinstance(placement.get("workspace_id"), str)
        or not placement["workspace_id"]
        or placement["workspace_id"] != environment.get("PASEO_WORKSPACE_ID")
        or not isinstance(placement.get("cwd"), str)
        or placement["cwd"] != environment.get("PASEO_AGENT_CWD")
    ):
        raise ValueError("placement does not match the delivery seat")
    absolute(placement["cwd"])
    absolute(placement["shared_git_config"])
    if not placement_id(placement["provider_session_id"]):
        raise ValueError("expected the exact Claude provider session")
    return placement


def guard_decision(guard: Path, config: str, raw: bytes) -> dict[str, Any]:
    """Call the guard with inert stdin and validate its hook reply."""
    result = subprocess.run(
        [guard, "--delivery-command-guard", config],
        input=raw,
        capture_output=True,
        check=True,
        timeout=5,
    )
    reply = object_json(result.stdout)
    specific = reply.get("hookSpecificOutput")
    if reply and (
        not isinstance(specific, dict)
        or specific.get("hookEventName") != "PreToolUse"
        or specific.get("permissionDecision") != "deny"
        or not specific.get("permissionDecisionReason")
    ):
        raise ValueError("unexpected guard reply")
    return reply


def verify_guard(guard: Path) -> None:
    """Require a compatible companion before writing staged settings."""
    config = "/delivery-fixture/protected"
    event = {
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "cwd": "/delivery-fixture",
        "tool_input": {"command": "pwd"},
    }
    if guard_decision(guard, config, json.dumps(event).encode()) != {}:
        raise ValueError("guard did not defer a benign fixture")
    event["tool_input"]["command"] = f"touch {config}"
    expected = deny("Writing shared Git configuration is blocked.")
    if guard_decision(guard, config, json.dumps(event).encode()) != expected:
        raise ValueError("guard did not deny a protected scratch fixture")


def run_hook(directory: Path, guard: Path) -> dict[str, Any]:
    """Defer unaffected sessions and run only the installed guard binary."""
    try:
        placement = admitted_placement(directory, dict(os.environ))
        if placement is None:
            return {}
        raw = sys.stdin.buffer.read(MAX_INPUT + 1)
        if len(raw) > MAX_INPUT:
            raise ValueError("oversized hook input")
        event = object_json(raw)
        if (
            event.get("hook_event_name") != "PreToolUse"
            or event.get("tool_name") != "Bash"
            or event.get("cwd") != placement["cwd"]
            or event.get("session_id") != placement["provider_session_id"]
        ):
            raise ValueError("hook does not match admitted placement")
        return guard_decision(guard, placement["shared_git_config"], raw)
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        AttributeError,
        argparse.ArgumentTypeError,
        subprocess.SubprocessError,
    ):
        return deny("Kontor delivery placement or guard input is invalid.")


def private_state_root(path: Path) -> None:
    """Require an operator-private directory without following a symlink."""
    metadata = path.lstat()
    if (
        not stat.S_ISDIR(metadata.st_mode)
        or metadata.st_uid != os.getuid()
        or metadata.st_mode & 0o077
    ):
        raise ValueError("Stop state root must be a private owned directory")


def stop_decision(
    handler: Path, checkout: str, state: Path, raw: bytes
) -> dict[str, Any]:
    """Call the Stop validator; only its valid JSON decision can block."""
    result = subprocess.run(
        [
            sys.executable,
            str(handler),
            "stop",
            "--checkout",
            checkout,
            "--state",
            str(state),
        ],
        input=raw,
        capture_output=True,
        check=True,
        timeout=5,
    )
    reply = object_json(result.stdout)
    if reply and (
        set(reply) != {"decision", "reason"}
        or reply.get("decision") != "block"
        or not isinstance(reply.get("reason"), str)
        or not reply["reason"]
    ):
        raise ValueError("unexpected Stop reply")
    return reply


def verify_stop_handler(handler: Path) -> None:
    """Check a real one-block/second-stop/clean cycle before staging."""
    regular_file(handler)
    with tempfile.TemporaryDirectory(prefix="delivery-stop-check-") as name:
        root = Path(name).resolve()
        checkout, state, evidence = (
            root / n for n in ("checkout", "state", "evidence")
        )
        for path in (checkout, state, evidence):
            path.mkdir(mode=0o700)
        event = {
            "hook_event_name": "Stop",
            "cwd": str(checkout),
            "session_id": "00000000-0000-4000-8000-000000000201",
            "prompt_id": "00000000-0000-4000-8000-000000000301",
            "stop_hook_active": False,
            "last_assistant_message": f"Evidence: `{evidence}`",
        }
        raw = json.dumps(event).encode()
        if (
            stop_decision(handler, str(checkout), state, raw).get("decision")
            != "block"
        ):
            raise ValueError("Stop handler did not block an unsealed fixture")
        if stop_decision(handler, str(checkout), state, raw) != {}:
            raise ValueError("Stop handler did not cap the repeated prompt")
        event.update(stop_hook_active=True)
        if (
            stop_decision(
                handler, str(checkout), state, json.dumps(event).encode()
            )
            != {}
        ):
            raise ValueError("Stop handler blocked the second Stop")
        event.update(
            prompt_id="00000000-0000-4000-8000-000000000302",
            stop_hook_active=False,
            last_assistant_message="Completed focused checks.",
        )
        if (
            stop_decision(
                handler, str(checkout), state, json.dumps(event).encode()
            )
            != {}
        ):
            raise ValueError("Stop handler blocked the clean control")


def run_stop_hook(
    directory: Path, handler: Path, state_root: Path
) -> dict[str, Any]:
    """Scope Stop to the same native placement; any dispatch failure allows Stop."""
    try:
        placement = admitted_placement(directory, dict(os.environ))
        if placement is None:
            return {}
        raw = sys.stdin.buffer.read(MAX_INPUT + 1)
        if len(raw) > MAX_INPUT:
            return {}
        event = object_json(raw)
        if (
            event.get("hook_event_name") != "Stop"
            or event.get("cwd") != placement["cwd"]
            or event.get("session_id") != placement["provider_session_id"]
        ):
            return {}
        private_state_root(state_root)
        state = state_root / placement["agent_id"]
        state.mkdir(mode=0o700, exist_ok=True)
        private_state_root(state)
        return stop_decision(handler, placement["cwd"], state, raw)
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        AttributeError,
        argparse.ArgumentTypeError,
        subprocess.SubprocessError,
    ):
        return {}


def main() -> None:
    """Dispatch host staging, exact replacement or the Claude hook."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    stage = commands.add_parser("stage")
    stage.add_argument("--settings", type=absolute, required=True)
    stage.add_argument("--out", type=absolute, required=True)
    stage.add_argument("--placements", type=absolute, required=True)
    stage.add_argument("--guard", type=absolute, required=True)
    stage.add_argument("--stop-handler", type=absolute)
    stage.add_argument("--stop-state-root", type=absolute)
    replace = commands.add_parser("replace")
    replace.add_argument("--settings", type=absolute, required=True)
    replace.add_argument("--expected", required=True)
    replace.add_argument("--replacement", type=absolute, required=True)
    replace.add_argument("--replacement-hash", required=True)
    hook = commands.add_parser("pre-tool-use")
    hook.add_argument("--placements", type=absolute, required=True)
    hook.add_argument("--guard", type=absolute, required=True)
    stop = commands.add_parser("stop-handoff")
    stop.add_argument("--placements", type=absolute, required=True)
    stop.add_argument("--handler", type=absolute, required=True)
    stop.add_argument("--state-root", type=absolute, required=True)
    args = parser.parse_args()
    if args.command == "pre-tool-use":
        print(json.dumps(run_hook(args.placements, args.guard)))
        return
    if args.command == "stop-handoff":
        print(
            json.dumps(
                run_stop_hook(args.placements, args.handler, args.state_root)
            )
        )
        return
    try:
        if args.command == "stage":
            if bool(args.stop_handler) != bool(args.stop_state_root):
                raise ValueError(
                    "Stop handler and state root must be supplied together"
                )
            verify_guard(args.guard)
            runner = shlex.join(
                [
                    sys.executable,
                    str(Path(__file__).resolve()),
                    "pre-tool-use",
                    "--placements",
                    str(args.placements),
                    "--guard",
                    str(args.guard),
                ]
            )
            command = (
                f'if [ "${{{OPT_IN}:-}}" = "1" ]; then {runner} || exit 2; fi'
            )
            original, metadata = regular_file(args.settings)
            updated = render_settings(original, command)
            if args.stop_handler:
                private_state_root(args.stop_state_root)
                verify_stop_handler(args.stop_handler)
                stop_runner = shlex.join(
                    [
                        sys.executable,
                        str(Path(__file__).resolve()),
                        "stop-handoff",
                        "--placements",
                        str(args.placements),
                        "--handler",
                        str(args.stop_handler),
                        "--state-root",
                        str(args.stop_state_root),
                    ]
                )
                # A Stop hook failure must never become Claude's exit-2 block.
                stop_command = (
                    f'if [ "${{{OPT_IN}:-}}" = "1" ]; then '
                    f"{stop_runner} || printf '{{}}\\n'; fi"
                )
                updated = render_settings(updated, stop_command, "Stop")
            fd = os.open(args.out, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            with os.fdopen(fd, "wb") as output:
                output.write(updated)
            print(
                json.dumps(
                    {
                        "original_sha256": digest(original),
                        "staged_sha256": digest(updated),
                        "original_mode": oct(stat.S_IMODE(metadata.st_mode)),
                    }
                )
            )
        else:
            replace_settings(
                args.settings,
                args.expected,
                args.replacement,
                args.replacement_hash,
            )
    except (
        OSError,
        ValueError,
        TypeError,
        subprocess.SubprocessError,
    ) as error:
        parser.exit(2, f"{error}\n")


if __name__ == "__main__":
    main()

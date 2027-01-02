"""Correlate a terminal native reply. Never accept a verdict or deliver a message."""

from __future__ import annotations

import hashlib
import json
import re
import shlex
import sqlite3
import subprocess
import time
from collections.abc import Callable
from pathlib import Path

from . import continuation, direct, guidance

INPUT_TYPES = ("user_message", "parent_input")


def peer(item: dict) -> bool:
    """Paseo can represent a new peer input as a completed tool, even on the same turn."""
    return (
        "agentMessage" in item
        or item.get("name") == "agent_message"
        or str(item.get("callId", "")).startswith("paseo-agent-message:")
    )


def new_input(item: dict) -> bool:
    """Any message to the session, also a heartbeat or pull request notice from Paseo."""
    return (
        item.get("type") in INPUT_TYPES
        or peer(item)
        or str(item.get("callId", "")).startswith(("paseo-system:", "paseo-change-request:"))
    )


def _digest(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def _id(value: str) -> str:
    if len(guidance._text(value)) > 256 or not value.isprintable() or value.strip() != value:
        raise ValueError("Invalid native reply identity.")
    return value


def _route(attempt):
    fields = ("account", "provider", "model", "mode", "effort", "nonce")
    return guidance._hash([attempt[k] for k in fields])


def wait(state, attempt, labels, rows, seconds, place=None, title=None, *, recheck=None):
    """Observe only a running reserved input, within the existing foreground wait."""
    if seconds <= 0:
        return None
    try:
        previous = state["recovery"]["attempts"]
        active = previous[-1] if previous else attempt
        transport = active.get("resume") or active.get("switch") or {}
        expected = _id(active.get("accepted_id", transport.get("id")))
        user = next(row for row in reversed(rows) if row.get("type") in INPUT_TYPES)
        if user.get("messageId") != expected or _digest(user["text"]) != active["prompt_hash"]:
            return None
        switching = bool(active.get("switch"))
        window = 20 if switching else 10
        if switching and place and title:
            window = continuation.SWITCH_WAIT
        retained = attempt.get("reuse") or attempt.get("correction") or {}
        operation = dict(
            step="terminal",
            labels=retained.get("labels", labels),
            input=expected,
            prompt=active["prompt_hash"],
            switching=switching,
            provider=attempt["provider"],
            model=attempt["model"],
            deadline=int(1000 * (time.time() + min(window, seconds))),
        )
        if switching and attempt["provider"] == "claude" and place and title:
            operation["handoff"] = continuation.switch_request(attempt, place, title, active, "proof")
        if recheck is None:
            witness = continuation._native(attempt, operation)
            return {} if witness == {"waiting": True} else witness
    except (OSError, ValueError, TypeError, KeyError, AttributeError, StopIteration):
        # Losing a live stream cannot create permission to retry or infer completion.
        return None
    # Keep authority and reservation failures outside the transport handler.
    operation["deadline"] = int(1000 * (time.time() + seconds))
    return continuation.foreground(attempt, operation, recheck)


def before_next_input(state, attempt, place, title, labels, rows, fields, *, probe=None) -> dict:
    """Match a displaced original exchange and any following input before retaining evidence."""
    window = None
    if probe is not None:
        # A full CLI page may have displaced even the original ready exchange.
        # Anchor the SDK tail to the CLI and re-read the original page during proof.
        if not rows:
            raise ValueError("History has no matching tail.")
        tail = rows[-1]
        if tail.get("type") not in ("assistant_message", "user_message") or any(
            peer(row) for row in rows
        ):
            raise ValueError("No matching current tail.")
        initial = continuation._native(
            attempt,
            dict(
                step="prefix",
                session=state["recovery"]["session"],
                tail=[tail["type"], _id(tail["messageId"]), _digest(guidance._text(tail["text"]))],
                ready=attempt["ready_id"],
                prompt=attempt["prompt_hash"],
            ),
        )
        rows = initial["rows"]
        if not isinstance(rows, list) or len(rows) not in (4, 5):
            raise ValueError("Incomplete original interval.")
        window = guidance._sha(initial["window"])
        identity = _id(rows[2]["messageId"])
        if (
            rows[0].get("messageId") != attempt["ready_id"]
            or rows[0].get("text") != probe
            or rows[1].get("text", "").strip() != "READY"
            or _digest(guidance._text(rows[2]["text"])) != attempt["prompt_hash"]
            or attempt.get("accepted_id", identity) != identity
        ):
            raise ValueError("Displaced send does not match the reservation.")
        attempt = dict(attempt, accepted_id=identity)
    if any(peer(row) for row in rows):
        raise ValueError("Cannot isolate a peer conversation.")
    boundary = next(
        (n for n, row in enumerate(rows) if n > 2 and row.get("type") == "user_message"), None
    )
    current = window is not None and len(rows) == 4 and not boundary
    if not current and (boundary is None or boundary < 4):
        raise ValueError("No separate native input after the reply.")
    last = rows[-1] if current else rows[boundary - 1]
    following = None if current else rows[boundary]
    ids = [_id(row["messageId"]) for row in (rows[0], rows[2], last, following) if row is not None]
    if (
        last.get("type") != "assistant_message"
        or guidance._text(last["text"]).startswith("[System Error] ")
        or continuation.checkpoint(fields, last)
        or continuation.quota_notice(attempt["provider"], "idle", last)
        or len(set(ids)) != len(ids)
    ):
        raise ValueError("Ambiguous original reply.")
    return proof(
        state,
        attempt,
        place,
        title,
        labels,
        rows[:boundary],
        following=None
        if current
        else [
            _id(following["messageId"]),
            guidance._sha(following["text"])
            if window
            else _digest(guidance._text(following["text"])),
        ],
        window=window,
    )


class _QueueReceipt:
    """Capture a native queue response separately from the immutable reply proof."""

    digest: str | None = None


class _ReviewResult:
    """Keep the selected body out of the evidence returned to dispatch."""

    text: str | None = None


def _rechecked_tools(rows, cwd, session=None):
    """Bind a repaired shell failure to a distinct later pass in this turn."""
    start = max(i for i, row in enumerate(rows) if row["type"] in INPUT_TYPES)
    calls = [row for row in rows[start + 1 :] if row["type"] == "tool_call"]
    if not any(row.get("status") == "failed" for row in calls):
        return None
    seen = set()
    passes = {}
    for row in reversed(calls):
        identity = _id(row["callId"])
        if identity in seen:
            raise ValueError("Repeated tool identity.")
        seen.add(identity)
        detail = row.get("detail")
        shell = (
            row.get("name") == "shell" and isinstance(detail, dict)
            and detail.get("type") == "shell" and detail.get("cwd") in (cwd, session)
            and isinstance(detail.get("cwd"), str) and Path(detail["cwd"]).is_absolute() and type(detail.get("exitCode")) is int
            and isinstance(detail.get("command"), str) and detail["command"].strip()
            and "…[truncated " not in detail["command"]
        )
        if row.get("status") == "completed" and row.get("error") is None:
            if row.get("name") == "shell" and (
                not isinstance(detail, dict) or type(detail.get("exitCode")) is not int
                or detail["exitCode"] != 0
            ):
                raise ValueError("Contradictory shell result.")
            if shell:
                command = (detail["cwd"], detail["command"])
                passes[command] = passes.get(command, 0) + 1
        elif (
            shell and row.get("status") == "failed" and detail["exitCode"] == 1
            and row.get("error") == {"message": "Command exited with code 1"}
            and passes.get((detail["cwd"], detail["command"]))
        ):
            passes[detail["cwd"], detail["command"]] -= 1
        else:
            raise ValueError("Unresolved tool failure.")
    return continuation.pool_hash(calls)


def _intermediate_tools(rows):
    """Correlate a completed Claude missing-file probe. No command is retried or trusted."""
    start = max(i for i, row in enumerate(rows) if row["type"] in INPUT_TYPES)
    calls = [row for row in rows[start + 1 :] if row["type"] == "tool_call"]
    if len({_id(row["callId"]) for row in calls}) != len(calls):
        raise ValueError("Repeated tool identity.")
    failed = False
    for row in calls:
        detail = row["detail"]
        command = guidance._text(detail["command"])
        if (
            row["name"] != "Bash" or detail["type"] != "shell"
            or set(row) != {"type", "name", "callId", "status", "detail", "error"}
            or "…[truncated " in command
        ):
            raise ValueError("Unrecognized shell result.")
        if row["status"] == "completed" and row["error"] is None:
            if (
                set(detail) != {"type", "command", "output"}
                or not isinstance(detail["output"], str) or "…[truncated " in detail["output"]
            ):
                raise ValueError("Incomplete command.")
            continue
        error = row["error"]
        # A compound command can end in a missing path probe. Prove that
        # final exit only. It says nothing about the correctness of the work.
        lookup = re.search(r"(?:^|[;\n] *)ls(?: -[lad]+)? ([\w./][\w./-]*)\Z", command)
        output = error["content"]
        if (
            row["status"] != "failed" or set(detail) != {"type", "command"}
            or set(error) != {"type", "tool_use_id", "is_error", "content"}
            or error["type"] != "tool_result" or error["is_error"] is not True
            or error["tool_use_id"] != row["callId"] or not lookup
            or not output.startswith("Exit code 1\n") or "…[truncated " in output
            or not output.rstrip().endswith("\nls: " + lookup[1] + ": No such file or directory")
        ):
            raise ValueError("Unresolved tool failure.")
        # A listing or checksum of a rejection artifact is not a refusal.
        lines = [line for line in output.splitlines() if not re.fullmatch(
            r"(?:[0-9a-f]{64}  )?[\w.-]+\.[\w]+", line
        )]
        if continuation._REFUSAL_TEXT.search("\n".join(lines)) or re.search(
            r"timed? ?out", output, re.IGNORECASE
        ):
            raise ValueError("Refused tool.")
        failed = True
    if not failed or calls[-1]["status"] != "completed":
        raise ValueError("No later completed call.")
    return continuation.pool_hash(calls)


def watched_resume(state):
    """Only new, non-review watches on their original session qualify."""
    recovery = state.get("recovery") or {}
    steps = recovery.get("attempts")
    return (
        state.get("watch_rechecks") is True and "initiator" not in state
        and not state.get("review_required") and not state.get("review_binding")
        and "checkpoint_proof" not in state
        and recovery.get("watch") and recovery["watch"] == state.get("watch_intent")
        and steps and all("resume" in step and "switch" not in step for step in steps)
    )


# Tools of a reviewer that are over when their result arrives. A subagent, for example, is not in this list.
# The checkout is compared separately, so a file written there still holds the review.
_TOOLS = dict(Bash="shell", Read="read", Write="write", Edit="edit", Grep="search", Glob="search",
              WebFetch="fetch", WebSearch="search", ToolSearch="unknown", TaskStop="unknown")
_BACKGROUND = re.compile(r"(?m)^Command (running in |did not complete within |was (manually backgrounded|moved to the background))")
_CONFIRMATION_SUFFIX = " 2>&1; printf '\\nexit=%s\\n' \"$?\"; }"


def _single_quoted_word(value: str) -> str:
    return "'" + value.replace("'", "'\"'\"'") + "'"


def _confirmation_word(value: str) -> str | None:
    """Decode one shell word made only of single-quoted pieces and allowed quote joins."""
    if not value:
        return None
    pieces = []
    index = 0
    while True:
        if index >= len(value) or value[index] != "'":
            return None
        end = value.find("'", index + 1)
        if end == -1:
            return None
        pieces.append(value[index + 1:end])
        index = end + 1
        if index == len(value):
            break
        if value.startswith("\\'", index):
            pieces.append("'")
            index += 2
        elif value.startswith("\"'\"", index):
            pieces.append("'")
            index += 3
        else:
            return None
        if index >= len(value) or value[index] != "'":
            return None
    return "".join(pieces)


def confirmation_shell_command(cwd: str, command: str) -> str:
    """Return the exact shell wrapper that captures status without a native exit field."""
    return (
        "cd "
        + shlex.quote(cwd)
        + " && { sh -c "
        + _single_quoted_word(command)
        + _CONFIRMATION_SUFFIX
    )


def _confirmation_output(output: str) -> bool:
    lines = output.splitlines()
    if not lines:
        return False
    match = re.fullmatch(r"exit=([1-9][0-9]{0,2})", lines[-1])
    if not match or not 1 <= int(match.group(1)) <= 255:
        return False
    if any(line.startswith("exit=") for line in lines[:-1]):
        return False
    if not any(line.strip() for line in lines[:-1]):
        return False
    return "CONFIRM-FAILURE-V1" not in output and not _BACKGROUND.search(output)


def _confirmation_check(row: dict, cwd: str):
    detail = row.get("detail")
    if not isinstance(detail, dict) or detail.get("type") != "shell":
        return None
    detail_cwd = detail.get("cwd")
    detail_exit = detail.get("exitCode")
    command = detail.get("command")
    output = detail.get("output")
    if "cwd" in detail or "exitCode" in detail:
        if (
            "cwd" not in detail
            or "exitCode" not in detail
            or type(detail_exit) is not int
            or detail_exit != 0
            or detail_cwd != cwd
            or not isinstance(command, str)
            or not command
            or not isinstance(output, str)
        ):
            return None
        if (
            re.search(r"(?m)^exit=[1-9][0-9]{0,2}$", output)
            and re.sub(r"(?m)^exit=[0-9]+$", "", output).strip()
            and "CONFIRM-FAILURE-V1 " not in output
        ):
            return [row.get("callId"), cwd, command, output]
        return None
    if not isinstance(command, str) or not isinstance(output, str):
        return None
    prefix = "cd " + shlex.quote(cwd) + " && { sh -c "
    if not command.startswith(prefix):
        return None
    if not command.endswith(_CONFIRMATION_SUFFIX):
        return None
    word = command[len(prefix):len(command) - len(_CONFIRMATION_SUFFIX)]
    inner = _confirmation_word(word)
    if (
        inner is None
        or not inner.strip()
        or "exit=" in inner
        or "CONFIRM-FAILURE-V1" in inner
    ):
        return None
    if not _confirmation_output(output):
        return None
    return [row.get("callId"), cwd, command, output]


def confirmation_checks(rows: list[dict], start: int, cwd: str) -> list[list]:
    checks = []
    for row in rows[start + 1:]:
        if (
            row.get("type") != "tool_call"
            or row.get("status") != "completed"
            or row.get("error") is not None
        ):
            continue
        check = _confirmation_check(row, cwd)
        if check is not None:
            checks.append(check)
    return checks


def confirmation_reproduction(
    rows: list[dict], cwd: str, accepted_id: str, review_digest: str
) -> str:
    """Return the sealing reproduction hash, or refuse exactly like sealing does."""
    start = next(
        (i for i, row in enumerate(rows) if row.get("messageId") == accepted_id),
        None,
    )
    if start is None:
        raise ValueError("Require the accepted confirmation review input.")
    if any(
        new_input(row) for row in rows[start + 1:]
    ):
        raise ValueError("Later input prevents sealing this confirmation review.")
    if not rows or rows[-1].get("type") != "assistant_message":
        raise ValueError("Require the final confirmation review answer.")
    text = rows[-1].get("text")
    if not isinstance(text, str) or not text.strip() or _digest(text) != review_digest:
        raise ValueError("Require the exact sealed failure confirmation answer.")
    calls = [row for row in rows[start + 1:] if row.get("type") == "tool_call"]
    if any(
        row.get("status") != "completed" or row.get("error") is not None
        for row in calls
    ):
        raise ValueError("Unresolved reproduction tool call.")
    try:
        identities = {_id(row["callId"]) for row in calls}
    except (KeyError, TypeError, ValueError):
        raise ValueError("Repeated reproduction tool identity.") from None
    if len(identities) != len(calls):
        raise ValueError("Repeated reproduction tool identity.")
    if not confirmation_checks(rows, start, cwd):
        raise ValueError("Require captured evidence of the independent reproduction.")
    return continuation.pool_hash(calls)


def confirmation_proof_derivable(
    rows: list[dict], cwd: str, accepted_id: str, review_digest: str
) -> bool:
    """Return whether sealing would accept this exact native timeline."""
    try:
        confirmation_reproduction(rows, cwd, accepted_id, review_digest)
    except (KeyError, TypeError, ValueError):
        return False
    return True


def _ended_commands(calls: list[dict], provider="claude", *, require_launch=False,
                    failed_exits=False) -> tuple[list[dict], bool]:
    """Return the original calls and whether a matched task only permits retirement."""
    commands, waiting, stops, stopped = {}, set(), set(), set()
    foreground, notified, ended = set(), set(), set()
    retire_only = False
    others = []
    for row in calls:
        detail, name = row["detail"], row["name"]
        if name == "task_notification":
            # Paseo writes this entry when a command of Claude ended. It names the call that started it.
            meta = direct._mapping(row.get("metadata"))
            task, status, error = meta.get("taskId"), meta.get("status"), row.get("error")
            tool = meta.get("toolUseId")
            failed = status == "failed"
            if (provider != "claude" or row.get("mcp") or not row["callId"].startswith("task_notification_")
                    or meta.get("synthetic") is not True or meta.get("source") != "claude_task_notification"
                    or status not in ("completed", "failed", "stopped") or detail["type"] != "plain_text"
                    or not isinstance(task, str) or not task.strip() or task in ended
                    or tool not in commands or tool in notified
                    or row["status"] != ("failed" if failed else "completed")
                    or (failed and (not isinstance(error, dict) or set(error) != {"message"}
                                    or _INTERRUPTED.fullmatch(guidance._text(error["message"]))
                                    or detail.get("label") != error["message"]))
                    or (not failed and error is not None)):
                raise ValueError("Unknown review activity.")
            if commands[tool] is None:
                # A completed foreground call can explain a late notice.
                # It cannot establish a task identity or discharge another call.
                if require_launch or tool not in foreground or task in commands.values():
                    raise ValueError("Unknown review activity.")
                retire_only = True
            elif commands[tool] == task and task in waiting:
                waiting.remove(task)
            else:
                raise ValueError("Unknown review activity.")
            notified.add(tool)
            ended.add(task)
            if failed:
                result = re.fullmatch(r'Background command "[^"\r\n]+" failed with exit code ([1-9][0-9]{0,2})',
                                      error["message"])
                if not result or not _ordinary_exit(int(result[1])):
                    retire_only = True
            if status == "stopped":
                stopped.add(task)
            continue
        others.append(row)
        output = detail.get("output")
        if name == "Bash":
            commands[row["callId"]] = None
            if detail["type"] == "shell" and (row["status"] == "completed" and row.get("error") is None
                                              or failed_exits and _claude_exit(row)):
                foreground.add(row["callId"])
            if output is not None and not isinstance(output, str):
                raise ValueError("Unknown review activity.")
        moved = _BACKGROUND.findall(output) if isinstance(output, str) else ()
        if moved:
            task = re.search(_BACKGROUND.pattern + r".*?\bID: (\w+)", output)
            if name != "Bash" or len(moved) != 1 or not task or task[3] in commands.values() or task[3] in ended:
                raise ValueError("Background review activity.")
            if require_launch and not re.match(r"(?:\.(?=\s|$)|\s|$)", output[task.end():]):
                raise ValueError("Incomplete background task identity.")
            commands[row["callId"]] = task[3]
            waiting.add(task[3])
        if name == "TaskStop":
            target = direct._mapping(detail.get("input")).get("task_id")
            if (target not in set(commands.values()) - {None}
                    or require_launch and (target not in waiting or target in stops)):
                raise ValueError("Background review activity.")
            stops.add(target)
    if waiting or not stops.issubset(stopped):
        raise ValueError("Background review activity.")
    return others, retire_only or bool(stopped)


_REVIEW_PROVIDERS = {"claude", "codex", "opencode"}
_CODEX_SHELLS = {"Bash", "shell", "bash", "exec", "exec_command", "command"}
_LOCAL_TOOLS = dict(shell="shell", bash="shell", exec="shell", read="read", write="write", edit="edit",
                    grep="search", glob="search", apply_patch="edit", web_search="search")
_BROWSER_TOOLS = {"browser_snapshot", "browser_resize", "browser_click", "browser_evaluate",
                  "browser_screenshot", "browser_wait", "browser_navigate", "browser_close_tab"}
_DETACH = {"nohup", "disown", "setsid", "daemonize", "tmux", "screen", "bg", "coproc"}
_HERE = re.compile(r"""<<(-?)[ \t]*(['"]?)([\w.-]+)\2[ \t]*\n""")
_LITERAL = re.compile(r"[a-zA-Z0-9_./%+,=:@ -]+")
_SHELLS = {"sh", "bash", "zsh", "dash", "ksh"}
_BASH_FLAGS = re.compile(r"[-+][abcefhiklmnoprtuvxBCDEHOPT]+")
_OTHER_FLAGS = re.compile(r"[-+](?:[cefilnuvx]+o?|o)")
_LONG_FLAGS = {
    "bash": {"--login", "--noediting", "--noprofile", "--norc", "--posix", "--restricted", "--verbose"},
    "sh": {"--login"},
    "zsh": {"--login", "--no-rcs"},
}
_FD = re.compile(r"\d+(?=[<>])")
_GROUP_END = re.compile(r"(?:\]\]|\})(?=[\s;|&)]|$)")
_ENV_VALUE = re.compile(r'="\$([a-zA-Z_]\w*|\{[a-zA-Z_]\w*\})(?:/[a-zA-Z0-9_./-]*)?"(?=[\s;|&)]|$)')
_REDIRECT = re.compile(r"<<<|[<>]&|&>>?|<>|>>|>\||[<>]")
# Supported wrappers only. An unknown option may consume a command word.
_WRAPPERS = {
    "builtin": (set(), set()),
    "command": ({"-p", "-v", "-V"}, set()),
    "exec": ({"-c", "-l"}, {"-a"}),
    "env": ({"-i", "--ignore-environment"}, {"-u", "--unset", "-C", "--chdir"}),
    "sudo": ({"-n", "-E", "-H", "-S"}, {"-u", "--user", "-g", "--group", "-D", "--chdir"}),
    "time": ({"-p", "-v", "-a"}, {"-f", "-o"}),
    "timeout": ({"--foreground", "--preserve-status", "--verbose", "-v"},
                {"-k", "--kill-after", "-s", "--signal"}),
}


def _iteration_call(scope, words, text):
    """Recognize one direct path probe for retirement only, never for proof."""
    bound = scope.pop("bound", None)
    if len(words) > 3 and words[0] == "for" and words[2] == "in" and re.fullmatch(r"[a-zA-Z_]\w*", words[1]):
        # A loop over absolute paths may include directory stars or a
        # suffix glob. Disallow any possible launch, shell or wrapper name.
        excluded = _DETACH | _SHELLS | _WRAPPERS.keys() | {"eval", "trap"}
        for path in words[3:]:
            if (not re.fullmatch(r"/(?:(?:[\w.+-]+|\*)/)*[\w.+-]+\*?", path)
                    or any(name.startswith(path.rsplit("/", 1)[-1].rstrip("*")) for name in excluded)):
                return False
        scope["bound"] = "\x01" + words[1]
    elif bound and words:
        # Only tests and display of the loop value may intervene. Any
        # assignment, wrapper or other command loses this one-use binding.
        body = words[1:] if words[0] == "do" else words
        if body and body[0] in ("test", "[", "echo") and all(
                arg == "]" or _LITERAL.fullmatch(arg.replace(bound, "v"))
                or re.fullmatch(r"[a-zA-Z_]\w*=\x01\x02" + bound[1:], arg) for arg in body[1:]):
            scope["bound"] = bound
        elif body and body[0] == bound and text.strip().removeprefix("do ").lstrip().startswith('"' + bound + '"'):
            scope["retire"] = True
            return True
    return False


def _check_command(part, depth, heredoc=False, scope=None):
    # Only an unquoted operator can have introduced the NUL token.
    text = "".join(part)
    raw = iter(shlex.split(text))
    words = []
    for word in raw:
        if word.startswith("\0"):
            if word == "\0<<<":
                heredoc = True
            if next(raw, "\0").startswith("\0"):
                raise ValueError
        else:
            words.append(word)
    if scope is not None and _iteration_call(scope, words, text):
        return
    wrapper = None
    operand = False
    for index, word in enumerate(words):
        if wrapper == "env" and not operand and re.fullmatch(r"[a-zA-Z_]\w*=\x01\x02[a-zA-Z_]\w*", word):
            continue  # one quoted scalar assignment, never an option or executable
        if word.startswith("="):
            raise ValueError  # Zsh can expand =name to an executable path
        if (operand or wrapper) and not _LITERAL.fullmatch(word):
            raise ValueError
        if operand:
            operand = False
            continue
        if wrapper and word.startswith("-"):
            flags, options = _WRAPPERS[wrapper]
            if wrapper == "command" and word in ("-v", "-V"):
                return  # lookup only, nested substitutions were checked separately
            if wrapper == "timeout" and word.startswith(("--signal=", "--kill-after=")):
                continue
            if word == "--":
                if wrapper != "timeout":
                    wrapper = None
            elif word in options:
                operand = True
            elif word not in flags:
                raise ValueError
            continue
        if wrapper == "timeout":
            if not re.fullmatch(r"(?:\d+(?:\.\d*)?|\.\d+)[smhd]?", word):
                raise ValueError
            wrapper = None
            continue
        if re.match(r"[A-Za-z_]\w*(?:\[[^\]]+\])?\+?=", word):
            continue
        if word not in ("!", "{", "[", "[[") and not _LITERAL.fullmatch(word):
            raise ValueError  # executable names must be literal paths or words
        name = word.rsplit("/", 1)[-1]
        if name in _WRAPPERS:
            wrapper = name
            continue
        if name in _DETACH or name == "eval":
            raise ValueError
        if name == "trap":
            args = words[index + 1:]
            if args and args[0] == "--":
                args = args[1:]
            if args and args[0] not in ("-p", "-l", "-"):
                if "\x01" in args[0] or args[0].lstrip().startswith("$"):
                    raise ValueError
                _check_shell(args[0], depth + 1)
            break
        if name in _SHELLS:
            if words[index + 1:] in (["--version"], ["--help"]):
                return
            if heredoc:
                raise ValueError  # stdin can be executable
            # Scan only interpreter options. A script's own arguments
            # (e.g. --check) cannot select shell command mode.
            pos = index + 1
            command = False
            while pos < len(words):
                flag = words[pos]
                if flag == "--":
                    pos += 1
                    break
                if not flag.startswith(("-", "+")):
                    break
                if flag in _LONG_FLAGS.get(name, ()):
                    pos += 1
                    continue
                if name == "bash" and flag in ("--rcfile", "--init-file"):
                    pos += 2
                    continue
                # Only Bash clusters can contain multiple option names.
                # Elsewhere require a single final o with a separate name.
                if not (_BASH_FLAGS if name == "bash" else _OTHER_FLAGS).fullmatch(flag):
                    raise ValueError
                command |= "c" in flag
                after = pos + 1 + flag.count("o") + flag.count("O")
                if any(not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_-]*", opt) for opt in words[pos + 1:after]):
                    raise ValueError
                pos = after
            if (pos >= len(words) or words[pos] in ("-", "/dev/stdin", "/dev/fd/0")
                    or not all(_LITERAL.fullmatch(arg) for arg in words[index + 1:pos])
                    or not command and not _LITERAL.fullmatch(words[pos])):
                raise ValueError  # options and script paths must be literal
            if command:
                script = words[pos]
                if "\x01" in script or script.lstrip().startswith("$"):
                    raise ValueError
                # Other shells disagree on operator semantics (including
                # &> and |&). Only check a simple literal command there.
                if name != "bash" and not re.fullmatch(r"[a-zA-Z0-9_./%+,=:@ \t-]+", script):
                    raise ValueError
                _check_shell(script, depth + 1)
            break
        if name in ("case", "function"):
            raise ValueError  # these command boundaries require a grammar
        if name in ("for", "select", "repeat"):
            # An "in" list is data up to the next separator. Otherwise
            # skip the variable or repeat count, then check the body.
            if name != "repeat" and len(words) > index + 2:
                if words[index + 2] == "in":
                    break
                if words[index + 2] not in ("do", "{"):
                    raise ValueError
            operand = True
            continue
        if name in ("then", "elif", "else", "do", "if", "while", "until", "!", "{",
                    "always", "nocorrect", "noglob", "-"):
            continue
        break


# A plain foreground diff of two single-file substitution filters. Never
# accept nested shell syntax, scripts, secondary commands or output helpers.
_FILTER = (r"<\(sed[ \t]+'s/(?:[A-Za-z0-9._*^$+\[\] -]|\\/)+/[A-Za-z0-9._-]*/g?'"
           r"[ \t]+[A-Za-z0-9_./](?:[A-Za-z0-9_./-]|\$[A-Za-z_])*\)")
_COMPARISON = re.compile(_FILTER + r"[ \t]+" + _FILTER
                         + r"(?=[ \t]*(?:>[ \t]*/dev/null[ \t]*)?(?:&&|[;\n]|\Z))")


# comm drains both sorted file lists. These read-only pipelines use only
# literal object IDs. The enclosing shell exit never certifies the review.
_CHANGED_FILES = r"<\(git diff --name-only [0-9a-f]{40} [0-9a-f]{40} \| sort\)"
_OVERLAP = re.compile(r"comm -12 " + _CHANGED_FILES + " " + _CHANGED_FILES + r"(?:; echo [A-Za-z0-9_]+)?")


# The process scan cannot disprove a queued job. For this exceptional
# retirement only, hold even ambiguous mentions of service/scheduler tools
# anywhere in a shell command, including wrappers and embedded scripts.
_JOB_LAUNCH = re.compile(
    r"(?<![a-z0-9_.-])(?:launchctl|launchd|crontab|cron|at|batch|systemctl|systemd-run|"
    r"osascript|automator|shortcuts|xpcproxy|open(?!\())(?![a-z0-9_-])"
)


def _scheduled(command):
    text = command.lower().replace("\\\n", "")
    return _JOB_LAUNCH.search(text.translate(str.maketrans("", "", "'\"\\")))


def _check_shell(text, depth=0, pos=0, end="", *, scope=None):
    """Check explicit detach syntax only. Never expand words, source files or run commands."""
    if depth > 8 or "\0" in text or not depth and ("\x01" in text or "\x02" in text):
        raise ValueError
    part = []
    quote = False
    while pos < len(text):
        c = text[pos]
        pos += 1
        if c == "\\":
            if pos == len(text):
                raise ValueError
            # shlex keeps these escapes inside double quotes. The outer
            # shell removes them before a literal script or trap is read.
            if quote and text[pos] in "$`":
                part.append(text[pos])
            elif text[pos] != "\n":
                part.append(text[pos - 1:pos + 1])
            pos += 1
        elif not quote and c == "=" and (value := _ENV_VALUE.match(text, pos - 1)):
            part.append("=\x01\x02" + value[1].strip("{}"))  # retain the displayed variable name
            pos = value.end()
        elif not quote and text.startswith(("$'", '$"'), pos - 1):
            if text[pos] == "'" and text[text.index("'", pos + 1) - 1] == "\\":
                raise ValueError  # ambiguous ANSI-C quote boundary
            part.append("\x01")  # retain the quote form across shlex.split
        elif c == '"':
            quote = not quote
            part.append(c)
        elif not quote and c == end:
            _check_command(part, depth)
            return pos
        elif not quote and text.startswith(("<(", ">("), pos - 1):
            # Only a closed, independently checked turn can request the
            # additional local process census. Never grant a foreground exit.
            pair = _COMPARISON.match(text, pos - 1)
            if (depth or not scope or not scope.get("closed_comparison") or not pair
                    or not re.fullmatch(r"\s*(?:do\s+)?diff(?:[ \t]+-q)?[ \t]+", "".join(part))):
                raise ValueError
            scope["comparison"] = True
            part.append("input1 input2")
            pos = pair.end()
        elif c == "`":
            raise ValueError  # legacy substitution has its own escaping rules
        elif text.startswith("$(", pos - 1):
            pos = _check_shell(text, depth + 1, pos + 1, ")")
            part.append("\x01")
        elif c == "$":
            part.append("\x01")  # expansion may supply data, never executable text
        elif not quote and c == "(":
            # A bare group can introduce a fresh command position. Never
            # flatten a function signature into its first body command.
            if re.match(r"\s*\)", text[pos:]) and not (part and part[-1] == "="):
                raise ValueError
            if scope is not None:
                scope.pop("bound", None)
            _check_command(part, depth)
            part.clear()
            pos = _check_shell(text, depth + 1, pos, ")")
        elif not quote and (not part or part[-1].isspace()) and (close := _GROUP_END.match(text, pos - 1)):
            # Zsh permits an adjacent body after a test or brace group.
            if scope is not None:
                scope.pop("bound", None)
            _check_command(part, depth)
            part.clear()
            pos = close.end()
        elif quote:
            part.append(c)
        elif c == "'":
            stop = text.index("'", pos) + 1
            part.append(text[pos - 1:stop])
            pos = stop
        elif c == "#" and (not part or part[-1].isspace()):
            pos = text.find("\n", pos)
            if pos < 0:
                pos = len(text)
        elif c.isdigit() and (not part or part[-1].isspace()) and (
                fd := _FD.match(text, pos - 1)):
            pos = fd.end()
        elif text.startswith("<<", pos - 1) and not text.startswith("<<<", pos - 1):
            # Consume a single literal header and body together. No
            # pending delimiter can cross a group or command boundary.
            here = _HERE.match(text, pos - 1)
            if not here or not part:
                raise ValueError
            if scope is not None:
                scope.pop("bound", None)
            _check_command(part, depth, heredoc=True)
            part.clear()
            tabs = r"\t*" if here[1] else ""
            stop = re.compile("^" + tabs + re.escape(here[3]) + "$", re.M).search(text, here.end())
            if not stop or not here[2] and re.search(r"\$\(|`|\\\n", text[here.end():stop.start()]):
                raise ValueError
            pos = stop.end()
        elif redirect := _REDIRECT.match(text, pos - 1):
            if redirect[0] == ">|" or text.startswith(("!", "|", "\\\n"), redirect.end()):
                raise ValueError  # ambiguous redirect modifier or continuation
            part.append(" \0" + redirect[0] + " ")
            pos = redirect.end()
        elif c in "&|;\n":
            if text.startswith(("&&", "||", "|&"), pos - 1):
                pos += 1
            elif c == "&":
                raise ValueError
            _check_command(part, depth, scope=scope)
            part.clear()
        else:
            part.append(c)
    if quote or end:
        raise ValueError
    _check_command(part, depth, scope=scope)


def _detached(command: str, *, scope=None) -> bool:
    try:
        _check_shell(command, scope={} if scope is None else scope)
    except ValueError:
        return True
    return False


_INTERRUPTED = re.compile(
    r"(?i)(?:command )?(?:timed? ?out(?: after [\d.]+ ?(?:ms|s|milliseconds?|seconds?|minutes?))?"
    r"|(?:interrupted|abort(?:ed)?|cancel(?:l?ed)?|killed)(?: by (?:the )?(?:user|signal(?: \w+)?))?"
    r"|signal (?:\d+|SIG[A-Z]+))[.!]?"
)


class ReviewRefusal(ValueError):
    """Fixed, public descriptions only. No provider or command text."""


_REFUSALS = {
    "connection": "Cannot reach the qualified local review session.",
    "session": "Wrong review session, changed peer input or incomplete timeline.",
    "queue": "Review has pending input, permissions, active work or an unavailable session.",
    "input": "Review readiness or original work input changed.",
    "turn": "Review seat, terminal row or timeline differs from the reserved turn.",
    "trace": "Review tool history differs or a failed command lacks a later started call.",
    "shell": "Background review shell has no matching confirmed exit before the answer.",
    "sequence": "Review has a gap, overlap, compaction or unresolved tool.",
    "failed": "Review lacks a live completion witness for a turn with failed commands.",
    "commit": "Review has no live completion witness or matching native commitment.",
}


def _ordinary_exit(code):
    # 124/125 are timeout failures. 126/127 are failed launches, 128
    # includes Git fatal errors. Signal exits start at 128 + 1.
    return type(code) is int and 0 <= code <= 128 and code not in (124, 125)


def _claude_exit(row):
    """A Claude command that reported an ordinary failed exit has ended."""
    error = row.get("error")
    if row["status"] != "failed" or not isinstance(error, dict) or row["detail"].get("exitCode") is not None:
        return False
    text = error.get("content", "")
    return bool(error.get("type") == "tool_result" and error.get("is_error") is True
                and error.get("tool_use_id") == row["callId"]
                and isinstance(text, str) and (status := re.match(r"Exit code ([1-9][0-9]{0,2})(?:\r?\n|\Z)", text))
                and _ordinary_exit(int(status[1]))
                and not _BACKGROUND.search(text))


def _review_shell(row, provider, *, comparisons=None, paired=False, unjudged=False):
    detail, error = row["detail"], row.get("error")
    command = guidance._text(detail["command"])
    meta = row.get("metadata", {})
    if (provider == "opencode" and row["status"] == "failed"
            and error == {"type": "permission.rejected", "message": "Permission denied: shell"}
            and set(detail) == {"type", "command"} and not meta):
        return  # A rejected request never ran.
    overlap = (comparisons is not None and provider == "opencode" and row["name"] == "shell"
               and row["status"] == "completed" and error is None and meta.get("status") == "completed"
               and meta.get("exit") == 0 and not _BACKGROUND.search(detail.get("output") or "")
               and bool(_OVERLAP.fullmatch(command)))
    scope = dict(closed_comparison=(comparisons is not None and provider == "claude"
                                    and row["name"] == "Bash" and row["status"] == "completed"
                                    and error is None and not _BACKGROUND.search(detail.get("output") or "")))
    detached = not (overlap or unjudged) and _detached(command, scope=scope)
    # An independently observed start and terminal result can establish an
    # ended command despite ambiguous syntax. Only retirement is possible,
    # and only after the closed turn passes the independent process census.
    runtime_end = (paired and scope["closed_comparison"] and row.get("callId") and detached)
    if ("…[truncated " in command and not unjudged or (detached and not runtime_end)
            or any(obj.get("signal") is not None or obj.get("timedOut") or obj.get("canceled")
                   for obj in (meta, detail))
            or meta.get("status") not in (None, "completed", "running")
            or meta.get("status") == "running" and not (
                provider == "opencode" and row["name"] == "shell" and row["status"] == "completed"
                and meta.get("shellID") and type(meta.get("pid")) is int
                and "exit" not in meta and "exitCode" not in detail)):
        raise ReviewRefusal("Review command may still be running. Check the original session.")
    if scope.get("retire") and not (provider == "opencode" and row["status"] == "completed"
                                    and error is None and meta.get("status") == "completed"):
        raise ReviewRefusal("An indirect review command needs an independent foreground exit.")
    if provider == "opencode" and meta.get("status") == "completed":
        code = meta.get("exit")
        if (not _ordinary_exit(code) or not _ordinary_exit(detail.get("exitCode", code))
                or detail.get("exitCode", code) != code):
            raise ReviewRefusal("Missing or inconsistent review command exit status.")
    else:
        code = detail.get("exitCode")
    if row["status"] == "completed" and error is None:
        if ((provider == "opencode" and meta.get("status") not in ("completed", "running"))
                or provider == "codex" and type(code) is not int
                or code is not None and not _ordinary_exit(code)):
            raise ReviewRefusal("Missing or interrupted review command exit status.")
        if scope.get("comparison") or runtime_end:
            comparisons.append(row["callId"])
            return True
        return overlap or scope.get("retire", False)
    if row["status"] == "failed" and provider == "codex" and _ordinary_exit(code) and code != 0:
        # The native exit field is authoritative. Depending on the adapter,
        # error can be absent, a generic exit message or the command's stderr.
        if error is None:
            return
        if isinstance(error, dict) and set(error) == {"message"}:
            text = guidance._text(error["message"])
            if (not _INTERRUPTED.fullmatch(text) and not _BACKGROUND.search(text)
                    and (not re.fullmatch(r"Command exited with code -?\d+", text)
                         or text == f"Command exited with code {code}")):
                return
    if row["status"] == "failed" and isinstance(error, dict):
        if provider == "claude":
            if _claude_exit(row):
                return
        elif _ordinary_exit(code) and code != 0 and error == {"message": f"Command exited with code {code}"}:
            return
    raise ReviewRefusal("Unconfirmed review command exit. Check the original session.")


def _denied_local(row):
    """OpenCode V2 preserves a rejected tool's input and structured error."""
    name, detail = row["name"], row["detail"]
    if (row["status"] != "failed" or row.get("metadata") or row.get("error") !=
            {"type": "permission.rejected", "message": f"Permission denied: {name}"}):
        return False
    if name in ("glob", "grep"):
        return (set(detail) == {"type", "toolName", "query"} and detail["toolName"] == name
                and isinstance(detail["query"], str) and bool(detail["query"].strip()))
    fields = {"read": {"offset", "limit"}, "write": {"content"},
              "edit": {"oldString", "newString", "unifiedDiff"},}
    return (name in fields and set(detail) <= {"type", "filePath"} | fields[name]
            and isinstance(detail.get("filePath"), str) and bool(detail["filePath"].strip()))


def _previous_reviewer(token, target):
    """Only the session of the assigned predecessor may supply review context."""
    from . import delivery

    review = token.get("review") or {}
    if not review.get("predecessor"):
        return False
    project = delivery._raw(guidance._sha(token["id"]))["terms"]["project"]
    with delivery._reader(project, False) as db:
        row = db.execute("""
            SELECT d.body FROM dispatch d JOIN pins p ON p.goal_id=d.goal
            JOIN results r USING(assignment_id) WHERE p.assignment_id=?
        """, (review["predecessor"],)).fetchone()
    if not row:
        return False
    state = json.loads(row[0])
    previous, attempt = state["delivery"], state["attempts"][-1]
    return (previous["id"] == token["id"] and previous["task"] == token["task"]
            and all(previous["review"][key] == review[key] for key in ("writer", "role", "revision"))
            and attempt["assignment_id"] == review["predecessor"] and attempt["agent_id"] == target)


def _review_activity(rows, provider, *, witnessed=False, comparisons=None, delivery=None, paired=False,
                     rejected=False):
    """Bind the complete CLI tool trace. The SDK separately checks ordering, exits and shell inventory."""
    activity = [r for r in rows[3:] if r["type"] in ("tool_call", "compaction")]
    calls = [r for r in activity if r["type"] == "tool_call"]
    if (not calls and not witnessed) or len({_id(r["callId"]) for r in calls}) != len(calls):
        raise ReviewRefusal("Missing or repeated review tools.")
    tabs = set()
    predecessor_read = False
    tools, retire_only = _ended_commands(calls, provider, failed_exits=True)
    for row in tools:
        detail, name, meta = row["detail"], row["name"], row.get("metadata", {})
        scoped_read = False
        kind = (_TOOLS if provider == "claude" else _LOCAL_TOOLS).get(name)
        if provider == "codex" and name in _CODEX_SHELLS:
            kind = "shell"
        elif witnessed and not row.get("mcp") and row["status"] == "completed":
            # Preserve the typed synchronous adapter projections, even when
            # their tool names differ. An arbitrary plug-in is not such a tool.
            if detail["type"] in ("read", "write", "edit", "search", "fetch"):
                kind = detail["type"]
        if provider == "opencode" and detail["type"] == "unknown" and row["status"] == "completed":
            tool = meta.get("paseoTool")
            if name == "execute":
                # The adapter can group tool discovery inside a single call.
                # Only read-only discovery is identifiable from its native nested calls.
                nested = meta.get("toolCalls")
                if (isinstance(nested, list) and nested and all(
                        c.get("tool") in ("search", "codebase-memory-mcp.list_projects")
                        and c.get("status") in ("completed", "error") for c in nested)):
                    kind = "unknown"
            elif tool and name == "paseo_" + tool:
                if tool in ("inspect_workspace", "get_agent_status"):
                    kind = "unknown"
                elif tool == "get_agent_activity":
                    # A completed history read is synchronous. Its contents
                    # supply no evidence for the current review.
                    args = direct._mapping(detail.get("input"))
                    target, limit = args.get("agentId"), args.get("limit", 1)
                    output = detail.get("output")
                    if (isinstance(target, str) and target.strip() and isinstance(output, str)
                            and args.keys() <= {"agentId", "limit"} and type(limit) is int and limit > 0
                            and meta.get("truncated", False) is False and row.get("error") is None
                            and direct._mapping(json.loads(output, object_pairs_hook=direct._unique)).get("agentId") == target
                            and _previous_reviewer(delivery or {}, target)):
                        if predecessor_read or "toolCalls" in meta:
                            raise ReviewRefusal("Require one scoped predecessor activity read.")
                        predecessor_read = True
                        scoped_read = row.get("mcp") == dict(server="paseo", tool="get_agent_activity")
                        kind = "unknown"
                elif tool == "browser_new_tab":
                    match = re.match(r"Created browser tab browserId=([\w-]+) ", detail["output"])
                    if match and match[1] not in tabs:
                        tabs.add(match[1])
                        kind = "unknown"
                elif tool in _BROWSER_TOOLS:
                    tab = detail["input"]["browserId"]
                    if tab in tabs:
                        if tool == "browser_close_tab":
                            if detail["output"].strip() != f"Closed browser tab {tab}.":
                                raise ReviewRefusal("Review browser closure is unconfirmed.")
                            tabs.remove(tab)
                        kind = "unknown"
        if not kind or kind != detail["type"] or (row.get("mcp") is not None and not scoped_read):
            raise ReviewRefusal("Unknown review tool. Check for outstanding work in the original session.")
        if kind == "shell":
            if _review_shell(row, provider, comparisons=comparisons, paired=paired, unjudged=rejected):
                retire_only = True
        elif row["status"] != "completed" or row.get("error") is not None:
            if provider == "opencode" and _denied_local(row):
                continue
            error = row.get("error")
            if not (provider == "claude" and row["status"] == "failed" and isinstance(error, dict)
                    and error.get("type") == "tool_result" and error.get("is_error") is True
                    and error.get("tool_use_id") == row["callId"]
                    and not continuation._tool_refused(row, provider)
                    and isinstance(error.get("content"), str)
                    and not _INTERRUPTED.fullmatch(error["content"].strip())):
                raise ReviewRefusal("Review tool has no confirmed terminal state.")
    if tabs:
        raise ReviewRefusal("Review browser is still open.")
    if comparisons and any(_scheduled(row["detail"]["command"]) for row in calls
                           if row.get("detail", {}).get("type") == "shell"):
        raise ReviewRefusal("Scheduled work cannot be excluded. Keep the original review pending.")
    return continuation.pool_hash(activity), retire_only or rejected


def clean_pass(end):
    """The CLI and SDK matched the ordinary PASS, without any retirement-only evidence."""
    return bool(end.get("review_end_sha256") and end.get("terminal_footer_sha256")
                and not {"hold", "adverse", "cleanup", "review_notices_sha256",
                         "review_processes_sha256"}.intersection(end))


def review_note(end):
    if clean_pass(end):
        return "Both histories match. The original lead can verify the exact PASS without another review."
    if end.get("review_notices_sha256"):
        return "End notices followed the review. Preserve the report and retire without a verdict."
    if end.get("cleanup"):
        return "Review task ended without a verified ordinary result. Preserve the report and retire without a verdict."
    if end.get("hold"):
        return "Review ended in HOLD without a witness. Record unconfirmed and inconclusive."
    return _REFUSALS["commit"]


def _end_marker(trace, rows):
    last = rows[-1]["text"].strip().splitlines()[-1]
    if last not in ("PASS", "REJECT", "HOLD"):
        raise ReviewRefusal("A finished review requires an explicit final verdict for retirement.")
    source = {"review_end_sha256": trace}
    if last == "REJECT":
        source["adverse"] = True
    if last == "HOLD":
        source["hold"] = True
    return source


def review_end(state, attempt, place, title, labels, rows, *, closed=False, notices=None) -> dict:
    """Compare the original peer check with saved history without inventing a live event."""
    watch = state.get("recovery") or {}
    delivery = state.get("delivery") or {}
    review = delivery.get("review") or {}
    original = attempt.get("parent_input") or {}
    if (
        not delivery.get("lifecycle") or review.get("role") not in ("QA", "AUD")
        or review.get("revision") != place["commit"] or delivery["goal"] != labels["operation"]
        or state["phase"] != "accepted" or state["attempts"] != [attempt]
        or state.get("parent_delivery") is not True or state.get("watch_rechecks") is not True
        or not watch.get("watch") or watch["watch"] != state.get("watch_intent")
        or watch["attempts"] or not original.get("owner")
        or original.get("id") != attempt.get("accepted_id") or attempt["provider"] not in _REVIEW_PROVIDERS
        or any(k in state for k in ("review_required", "review_binding", "separation_review",
                                    "initiator", "checkpoint_proof", "reply_proof"))
        or "reuse" in attempt or (attempt.get("correction") or {}).get("explicit")
        or len(rows) < 4 or rows[0].get("messageId") != attempt["ready_id"]
        or rows[2].get("messageId") != attempt["accepted_id"]
        or rows[-1]["type"] != "assistant_message"
        or guidance._text(rows[-1]["text"]).strip().splitlines()[-1] not in ("PASS", "REJECT", "HOLD")
        or continuation.snapshot(place)[0] != watch["checkout"]
    ):
        raise ValueError("Keep the original review pending.")
    witnessed = "review_witness" in state
    if witnessed and not notices:
        raise ReviewRefusal("Reconcile the retained review witness before retirement.")
    comparisons = [] if closed else None
    # A closed Claude rejection only retires. Once its known background tasks
    # ended, the wording of its other commands no longer holds it.
    rejected = (closed and attempt["provider"] == "claude"
                and guidance._text(rows[-1]["text"]).strip().splitlines()[-1] == "REJECT")
    trace = None if witnessed else _review_activity(
        rows, attempt["provider"], comparisons=comparisons, delivery=delivery, rejected=rejected)
    return proof(state, attempt, place, title, labels, rows, parent_final=witnessed,
                 end_trace=trace, comparisons=comparisons,
                 closed=closed, notices=notices)


def proof(
    state,
    attempt,
    place,
    title,
    labels,
    rows,
    *,
    terminal=None,
    guarded_final=False,
    issuing_final=False,
    parent_final=False,
    review_probe=None,
    read_result: _ReviewResult | _QueueReceipt | None = None,
    following=None,
    window=None,
    closed=False,
    end_trace=None,
    comparisons=None,
    notices=None,
    retire_plan=False,
    closed_plan=False,
    plan_moves=None,
) -> dict:
    """Compare independent SDK evidence with the CLI and original session reservation."""
    recovery = state.get("recovery")
    if not recovery:
        raise ValueError("Missing session enrollment.")
    standalone = not retire_plan and state.get("plan_challenge") and "epic" not in state["plan_challenge"]
    previous = recovery["attempts"]
    active = previous[-1] if previous else attempt
    saved = state.get("reply_proof")
    if "checkpoint_proof" in state:
        if saved is not None or review_probe is not None or state.get("review_required"):
            raise ValueError("A checkpoint cannot supply a final result.")
        saved = state["checkpoint_proof"]["observation"]
    if review_probe is not None:
        if (
            terminal
            or previous
            or rows is not None
            or not saved
            or "terminal_commit_sha256" not in saved
        ):
            raise ValueError("Only a sealed original review has a historical interval.")
        inputs = [
            [_id(attempt["ready_id"]), _digest(review_probe)],
            [_id(saved["input_id"]), guidance._sha(saved["input_sha256"])],
        ]
        last_hash = guidance._sha(saved["result_sha256"])
        last_id = _id(saved["message_id"])
    else:
        inputs = [
            [_id(r["messageId"]), _digest(r["text"])]
            for r in rows
            if r.get("type") in INPUT_TYPES
        ]
        last_hash = _digest(guidance._text(rows[-1]["text"]))
        last_id = _id(rows[-1].get("messageId"))
    if not inputs:
        raise ValueError("No accepted review input.")
    reproduction = None
    if state.get("confirmation_findings") and last_hash == state["confirmation_review"]:
        # Commit the observed command and diagnostic to the reply. Only an
        # independent verifier can judge their technical sufficiency.
        reproduction = confirmation_reproduction(
            rows,
            place["cwd"],
            attempt["accepted_id"],
            state["confirmation_review"],
        )
    admission = None
    if previous:
        transport = active.get("resume") or active.get("switch")
        if not transport or transport["id"] != active["accepted_id"]:
            raise ValueError("Missing continuation identity.")
        admission = transport["admission"]
    operation = dict(step="reply", labels=labels, inputs=inputs, ready=recovery["seq"])
    if standalone:
        from . import architect

        if closed_plan and saved and "plan_end_turn_sha256" in saved and "standalone_provider_sha256" not in saved:
            # Unchanged enrolled plan only. The old digest binds every native call
            # and the full provider history. Reproduce it without reclassifying
            # completed commands with a newer shell policy.
            calls = [r for r in rows if r["type"] == "tool_call"]
            if any(c.get("status") != "completed" or c.get("error") is not None
                   or c.get("name") == "task_notification" and (c.get("metadata") or {}).get("status") != "completed"
                   for c in calls):
                raise ValueError("Require completed calls for the received plan.")
            operation["receivedPlanEnd"] = guidance._sha(saved["plan_end_turn_sha256"])
        else:
            calls = architect.receipt_activity(rows)
        operation["standalonePlan"] = continuation.pool_hash(calls)
        # A native projection can omit a provider call entirely. Require
        # independent provider evidence even for an apparently empty turn.
        if terminal or saved and "terminal_event_sha256" in saved:
            operation["planEnd"] = architect.history(state, attempt, place, labels, rows)
    if attempt.get("parent_input") and (state.get("delivery") or {}).get("review"):
        operation["diagnoseReview"] = True
    if reuse := attempt.get("reuse"):
        if (review_probe or following or window or len(inputs) < 2
                or inputs[1][0] != reuse["message_id"]):
            raise ValueError("Retained assignment requires its exact live interval.")
        operation.update(labels=reuse["labels"], predecessor=reuse["anchor"],
                         nextInput=reuse["message_id"])
    elif correction := attempt.get("correction"):
        operation["labels"] = correction["labels"]
    guarded = (
        guarded_final and terminal and "initiator" in state and not saved and not recovery.get("watch")
        and not state.get("review_required") and not state.get("review_binding")
        and not any("switch" in step for step in previous)
    )
    # A passive read can only reproduce a sealed live observation. Never
    # upgrade an old reply or a host commitment into a repaired result.
    replay = saved is not None and "rechecked_sha256" in saved
    if replay and not (
        watched_resume(state) and not terminal and "terminal_event_sha256" in saved
        and "terminal_commit_sha256" not in saved
    ):
        raise ValueError("Changed watched observation.")
    issuing = issuing_final and terminal and not saved and watched_resume(state)
    if guarded or issuing or replay:
        trace = _rechecked_tools(rows, place["cwd"], continuation.session_cwd(place))
        if replay and (not trace or trace != guidance._sha(saved["rechecked_sha256"])):
            raise ValueError("Rechecked commands changed.")
        if trace:
            # Resumed turns also check the anchor in dispatch._guard_work.
            if not previous:
                role = continuation.verified_qa.bundle_role(place)
                if role == "SWE":
                    observed = continuation.snapshot(place, allow_descendant=True)[0]
                else:
                    observed = continuation.snapshot(place)[0]
                if observed != recovery["checkout"]:
                    raise ValueError("Checkout changed during a recheck.")
            operation["rechecked"] = trace
    if "review_witness" in state:
        from . import review_witness

        if (not parent_final or terminal or previous or end_trace or following or window
                or len(inputs) != 2 or not operation.get("diagnoseReview")
                or state["delivery"]["review"]["revision"] != place["commit"]
                or continuation.snapshot(place) != (recovery["checkout"], recovery["initial"])):
            raise ReviewRefusal("Changed review context or checkout. Keep the original order pending.")
        event = review_witness.read(state)
        comparisons = [] if closed and not saved else None
        paired = "reviewCalls" in event
        if paired and event["reviewCalls"] != continuation.pool_hash(
                [row for row in rows[3:] if row["type"] == "tool_call"]):
            raise ReviewRefusal("Review tool starts or results changed.")
        trace, retire_only = _review_activity(
            rows, attempt["provider"], witnessed=True, comparisons=comparisons, delivery=state["delivery"], paired=paired)
        if (trace != event["reviewTrace"] or saved and (
                saved.get("terminal_event_sha256") != event["event"]
                or saved.get("review_trace_sha256") != trace)):
            raise ReviewRefusal("Review witness or command trace changed.")
        operation["reviewTrace"] = trace
        if any(row["type"] == "compaction" for row in rows[3:]):
            if saved or not any(row["type"] == "tool_call" for row in rows[3:]):
                raise ReviewRefusal("Compaction cannot replace a sealed verdict or missing review activity.")
            operation["compacted"] = True
        if saved is None:
            terminal = event
    # Peer delivery has no host commitment. Lost events use the separate matching-history path.
    # An advisory plan receipt can separately attest the provider's original end_turn.
    trace = (terminal or {}).get("intermediate")
    if saved is not None and "intermediate_tools_sha256" in saved:
        if terminal or "terminal_event_sha256" not in saved or "terminal_commit_sha256" in saved:
            raise ValueError("Changed terminal source.")
        trace = guidance._sha(saved["intermediate_tools_sha256"])
    if trace and not previous:
        if (
            not parent_final or state.get("parent_delivery") is not True
            or state.get("watch_rechecks") is not True or not recovery.get("watch")
            or recovery["watch"] != state.get("watch_intent") or "initiator" in state
            or state.get("review_required") or state.get("review_binding")
            or state.get("separation_review") or state.get("confirmation_review")
            or "checkpoint_proof" in state
            or not attempt.get("parent_input") or attempt["provider"] != "claude"
            or "reuse" in attempt or "correction" in attempt
            or trace != _intermediate_tools(rows)
            or continuation.snapshot(place)[0] != recovery["checkout"]
        ):
            raise ValueError("Unconfirmed intermediate commands.")
        operation["intermediate"] = trace
    if review_probe is not None:
        operation["through"] = saved["through"]
    if end_trace is not None:
        if terminal or previous or saved or len(inputs) != 2 or review_probe:
            raise ValueError("A review end cannot supply completion evidence.")
        end_trace, retire_only = end_trace
        operation["reviewEnd"] = guidance._sha(end_trace)
    elif (not terminal and parent_final and state.get("plan_challenge")
          and (saved is None or "plan_end_turn_sha256" in saved)):
        from . import architect

        if closed or following is not None or window is not None or review_probe or read_result is not None:
            raise ValueError("Require the current idle advisory turn.")
        activity = architect.history(state, attempt, place, labels, rows)
        if retire_plan:
            if saved or "epic" in state["plan_challenge"]:
                raise ValueError("Only an unsealed standalone consultation may retire.")
            operation["retirePlan"] = activity
            if retire_plan == 2:
                operation["retirePlanVersion"] = 2
                operation["retireActivity"] = continuation.pool_hash(
                    [r for r in rows[3:] if r["type"] in ("tool_call", "compaction")])
        else:
            operation["planEnd"] = activity
    elif not terminal and (not saved or "terminal_commit_sha256" in saved):
        if not recovery.get("watch"):
            raise ValueError("No registered observer for a committed reply.")
        expected = active["prompt_hash"]
        if previous and active.get("switch"):
            expected = guidance._sha(active["switch"]["intent"]["composed"])
            if admission["composed"] != expected:
                raise ValueError("Changed native switch handoff.")
        operation["commit"] = expected
    if following is not None or window is not None:
        if previous or saved or terminal or "commit" not in operation:
            raise ValueError("Only an original committed reply can precede another input.")
        operation["following"] = following
        if window is not None:
            operation["window"] = window
    if state.get("review_required"):
        operation["reviewId"] = _id(state["review_input"])
        if terminal and not previous and not saved and recovery.get("watch"):
            # A foreground event must agree with an independently committed
            # original turn when present. Never upgrade an earlier observation.
            operation["liveCommit"] = active["prompt_hash"]
    receipt = type(read_result) is _QueueReceipt
    if receipt or (review_probe is not None and state.get("review_send_recovered")):
        if review_probe is None or "reviewId" not in operation or "commit" not in operation:
            raise ValueError("Queue receipts require the original committed review.")
        operation["queueResponseFor"] = operation["reviewId"]
    if read_result is not None and not receipt:
        if (
            type(read_result) is not _ReviewResult
            or read_result.text is not None
            or review_probe is None
            or "reviewId" not in operation
        ):
            raise ValueError("Only a sealed formal review can supply a result.")
        operation["reviewResult"] = dict(
            message=last_id,
            digest=last_hash,
            committed=guidance._sha(saved["terminal_commit_sha256"]),
            turn=guidance._sha(saved["turn_readback_sha256"]),
        )
    if closed_plan:
        # Replay a previously received plan, never create a new seal or
        # reinterpret an interrupted turn as a successful completion.
        if (closed or not standalone or not saved or not parent_final or terminal is not None
                or saved["assignment_id"] != attempt["assignment_id"] or "planEnd" not in operation):
            raise ValueError("Require the original standalone plan receipt.")
        closed = True
    if closed:
        if (
            previous
            or (terminal is not None and "reviewTrace" not in operation)
            or (not closed_plan and "commit" not in operation and end_trace is None and "reviewTrace" not in operation)
            or "checkpoint_proof" in state
            or recovery["watch"] != state.get("watch_intent")
            or len(inputs) != 2
            or following is not None
            or window is not None
        ):
            raise ValueError("Only the registered original commit can survive closure.")
        operation["closed"] = True
    if comparisons:
        if (not closed or saved or not retire_only or not operation.get("diagnoseReview")
                or continuation.snapshot(place) != (recovery["checkout"], recovery["initial"])):
            raise ReviewRefusal("Only a closed original review can retire a comparison.")
        operation["comparisons"] = comparisons
    if notices is not None:
        if saved or not (operation.get("reviewEnd") or operation.get("reviewTrace")):
            raise ReviewRefusal("End notices cannot replace an existing verdict.")
        operation["reviewNotices"] = guidance._sha(notices)
    if reproduction:
        operation["reproduction"] = reproduction
    if plan_moves is not None:
        if not (operation.get("planEnd") or operation.get("retirePlanVersion") == 2):
            raise ValueError("Require the original completed consultation.")
        operation["planMoves"] = guidance._sha(plan_moves)
    data = continuation._native(attempt, operation)
    if "reviewRefusal" in data:
        raise ReviewRefusal(_REFUSALS.get(data["reviewRefusal"], "Review proof unavailable."))
    if reproduction and data.get("reproduction") != reproduction:
        raise ValueError("Native reproduction evidence changed.")
    message = _id(data["message"])
    turn = _id(data["turn"])
    if (
        data["session"] != guidance._sha(recovery["session"])
        or data["status"] != ("closed" if closed else "idle")
        or (closed and data.get("attentionReason") != "finished")
        or data["error"] is not None
        or data["title"] != _digest(title)
        or data["workspace_id"] != place["workspace_id"]
        or data["cwd"] != continuation.session_cwd(place)
        or any(data[key] != attempt[key] for key in ("provider", "effort", "mode"))
        or (data["model"] != attempt["model"] and not (
            "reviewTrace" in operation and data.get("completedSession") is True
        ))
        or data["input"] != active["accepted_id"]
        or data["input"] != inputs[-1][0]
        or data["prompt"] != active["prompt_hash"]
        or data["prompt"] != inputs[-1][1]
        or data["last"] != last_hash
        or last_id != message
        or message == data["input"]
        or type(data["first"]) is not int
        or type(data["seq"]) is not int
        or not active.get("seq", recovery["seq"]) < data["first"] < data["seq"]
    ):
        raise ValueError("Native reply changed.")
    if previous and (admission["first"], admission["turn"], admission["session"]) != (
        data["first"],
        _digest(turn),
        data["session"],
    ):
        raise ValueError("Different continuation turn.")
    footer = guidance._sha(data["footer"])
    if end_trace is not None:
        if data.get("reviewEnd") != end_trace:
            raise ValueError("Review activity changed.")
        source = _end_marker(end_trace, rows)
        if retire_only:
            source["cleanup"] = True
        if data.get("cleanup") is True:
            source.update(cleanup=True, review_shells_sha256=guidance._sha(data["shells"]))
    elif retire_plan:
        if "retirePlan" not in operation or "planEnd" in data:
            raise ValueError("Missing original retirement evidence.")
        source = {"retired_plan_sha256": guidance._sha(data.get("retirePlan"))}
    elif "planEnd" in operation and not terminal and (not saved or "plan_end_turn_sha256" in saved):
        source = {"plan_end_turn_sha256": guidance._sha(data.get("planEnd"))}
    elif "commit" in operation:
        source = {"terminal_commit_sha256": guidance._sha(data.get("committed"))}
        if saved is not None and (
            saved.get("terminal_commit_sha256") != source["terminal_commit_sha256"]
            or "terminal_event_sha256" in saved
            or footer != saved.get("terminal_footer_sha256")
        ):
            raise ValueError("Saved completion changed.")
    elif saved is not None:
        source = {"terminal_event_sha256": guidance._sha(saved.get("terminal_event_sha256"))}
        if footer != saved.get("terminal_footer_sha256"):
            raise ValueError("Saved terminal evidence changed.")
    else:
        keys = (
            "session",
            "input",
            "prompt",
            "turn",
            "provider",
            "first",
            "seq",
            "message",
            "last",
            "footer",
        )
        if not terminal or any(terminal[k] != data[k] for k in keys):
            raise ValueError("No matching live completion and saved terminal row.")
        if "destination" in terminal or "pendingTurn" in terminal:
            # A partial transcript cannot establish admission, but its input
            # identity still constrains the independent post-completion read.
            destination = admission["destination"] if active.get("switch") else None
            if (
                not destination
                or terminal.get("destination", destination) != destination
                or terminal.get("pendingTurn", destination["turn"]) != destination["turn"]
            ):
                raise ValueError("Destination changed after live observation.")
        source = {"terminal_event_sha256": guidance._sha(terminal["event"])}
        if "liveCommit" in operation and "committed" in data:
            source = {"terminal_commit_sha256": guidance._sha(data["committed"])}
    if standalone:
        if operation["standalonePlan"] != data.get("standalonePlan"):
            raise ValueError("The native consultation activity changed.")
        provider = guidance._sha(data.get("planEnd"))
        # Reproduce old receipts without changing their sealed bytes.
        if not saved or "standalone_provider_sha256" in saved:
            source["standalone_provider_sha256"] = guidance._hash(
                ["kontor.standalone-provider.v1", data["standalonePlan"], provider])
    if "reviewTrace" in operation:
        if data.get("reviewTrace") != operation["reviewTrace"]:
            raise ReviewRefusal("Review tools differ between the CLI and SDK.")
        if notices or operation.get("compacted") or event.get("cleanup") or retire_only:
            # Check the original event, full trace and answer first. A
            # cleanup-only exit remains retirement-only after runtime unload.
            if saved or data.get("compacted") != operation.get("compacted"):
                raise ReviewRefusal("Review terminal history changed.")
            source = _end_marker(operation["reviewTrace"], rows)
            if operation.get("compacted"):
                source["compacted"] = True
            if event.get("cleanup") or retire_only:
                source["cleanup"] = True
        source["review_trace_sha256"] = operation["reviewTrace"]
        source["review_shells_sha256"] = guidance._sha(event["shells"])
    if comparisons:
        from . import review_processes

        try:
            source["review_processes_sha256"] = review_processes.retired(
                data.get("reviewWindow"), source["review_end_sha256"])
        except (OSError, ValueError, KeyError, AttributeError, subprocess.SubprocessError, OverflowError):
            raise ReviewRefusal("Cannot exclude surviving review processes. Keep the original review pending.") from None
        if continuation.snapshot(place) != (recovery["checkout"], recovery["initial"]):
            raise ReviewRefusal("Review checkout changed during process verification.")
    if notices is not None:
        if data.get("reviewNotices") != notices or "review_end_sha256" not in source:
            raise ReviewRefusal("Review end notices differ between the CLI and SDK.")
        source["review_notices_sha256"] = notices
    if reproduction:
        source["reproduction_sha256"] = reproduction
    if "intermediate" in operation:
        source["intermediate_tools_sha256"] = operation["intermediate"]
    if (issuing or replay) and "rechecked" in operation:
        source["rechecked_sha256"] = operation["rechecked"]
    if state.get("review_required"):
        if data["input"] != state["review_input"]:
            raise ValueError("A different input cannot answer this review.")
        source["turn_readback_sha256"] = guidance._sha(data.get("reviewTurn"))
    # Persist a bounded observation only. No prompt, response or provider data.
    bound = dict(
        scope=state["scope"],
        goal_id=labels["operation"],
        assignment_id=attempt["assignment_id"],
        route_sha256=_route(attempt),
        reviewer=dict(native_id=attempt["agent_id"], session_id=_id(data["sid"])),
        input_id=data["input"],
        input_sha256=data["prompt"],
        turn_id=turn,
        message_id=message,
        result_sha256=data["last"],
        **source,
        terminal_footer_sha256=footer,
        session_sha256=data["session"],
        first=data["first"],
        through=data["seq"],
    )
    observation = dict(bound, return_readback_sha256=guidance._hash(bound))
    if (replay or closed_plan) and observation != saved:
        raise ValueError("Saved recheck changed.")
    if "queueResponseFor" in operation:
        digest = guidance._sha(data.get("queueResponseSha256"))
        if observation != saved or state.get("review_send_sha256", digest) != digest:
            raise ValueError("Saved queue evidence changed.")
        if receipt:
            read_result.digest = digest
    if read_result is not None and not receipt:
        text = guidance._text(data.get("result"))
        if observation != saved or _digest(text) != last_hash:
            raise ValueError("Native review result changed.")
        read_result.text = text
    return observation


def _recheck_commit(project: str, goal: str, watch: str, evidence: dict, read_result=None) -> None:
    """Re-read only the exact registered assignment before returning its result."""
    from . import dispatch, watcher

    request = _registration(project, goal, watch)
    if read_result is not None:
        guidance._sha(request.get("grant"))
    pin = Path(request["config"])
    if guidance._config(pin)[0] != project:
        raise ValueError("Different review project.")
    current = dispatch._dispatch(
        pin,
        Path(request["host"]),
        request["binding"],
        Path(request["assignment"]),
        Path(request["placement"]),
        tuple(request["unavailable"]),
        tuple(request["excluded"]),
        watcher.check_handoff,
        lease=None,
        sealed_review=evidence,
        read_review_result=read_result,
    )
    if (
        current.get("status") != "review_rechecked"
        or current.get("reply_proof") != evidence
        or _registration(project, goal, watch) != request
    ):
        raise ValueError("Committed native reply no longer confirmed.")


def recover_ack(project, goal, state, verify):
    """Join a separately recorded native queue response to a sealed turn, without a send."""
    if state.get("review_send_sha256") or not state.get("review_required"):
        return
    proof = state["reply_proof"]
    if (
        not state.get("review_binding")
        or "terminal_commit_sha256" not in proof
        or state["review_input"] != proof["input_id"]
        or verify() is False
    ):
        raise ValueError("Queue response recovery requires the original authorized review.")
    watch = state["recovery"]["watch"]
    receipt = _QueueReceipt()
    _recheck_commit(project, goal, watch, proof, receipt)
    recovered = dict(
        state,
        review_send_sha256=guidance._sha(receipt.digest),
        review_send_recovered=True,
        revision=state["revision"] + 1,
    )
    start = _start(recovered, proof)
    _retained(recovered, goal, state["scope"], proof["assignment_id"], start, _canonical(start))
    if verify() is False:
        raise ValueError("Review authorization changed.")
    with guidance._history(project, wait=False) as db:
        row = db.execute(
            "SELECT revision,body FROM dispatch JOIN slots USING(goal) WHERE goal=? AND slot=?",
            (goal, state["slot"]),
        ).fetchone()
        if not row or row[0] != state["revision"] or json.loads(row[1]) != state:
            raise ValueError("Review changed during receipt recovery.")
        _registered(db, goal, watch)
        db.execute(
            "UPDATE dispatch SET revision=?,body=? WHERE goal=?",
            (recovered["revision"], json.dumps(recovered, sort_keys=True), goal),
        )
    state.update(recovered)


def _canonical(value: dict) -> str:
    return _digest(json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n")


def bind(bind_review, project, goal, scope, place, parent, attempt):
    """Link the owner's already committed assignment to this native reservation.

    The owner must bind idempotently and read back its initial checkpoint under
    its own lock. It receives hashes and placement identifiers only.
    """
    request = dict(
        project=project,
        goal_id=goal,
        scope=scope,
        assignment_id=attempt["assignment_id"],
        epic=place["epic"],
        task=place["task"],
        native_id=attempt["agent_id"],
        input_sha256=attempt["prompt_hash"],
    )
    assignment = bind_review(dict(request))
    if not isinstance(assignment, dict):
        raise ValueError("Missing review binding.")
    reviewer = assignment.get("reviewer")
    owner = assignment.get("owner")
    if (
        not isinstance(reviewer, dict)
        or not isinstance(owner, dict)
        or any(assignment.get(k) != request[k] for k in ("epic", "task", "input_sha256"))
        or reviewer.get("native_id") != request["native_id"]
        or _id(owner.get("native_id")) == reviewer["native_id"]
        or (parent and parent != owner["native_id"])
        or type(assignment.get("generation")) is not int
        or assignment["generation"] < 1
    ):
        raise ValueError("Review owner or assignment changed.")
    _id(owner.get("session_id"))
    if reviewer.get("session_id") is not None:
        _id(reviewer["session_id"])
    return dict(
        assignment_sha256=_canonical(assignment),
        request_key=_id(assignment.get("request_key")),
        placement_id=_id(reviewer.get("placement_id")),
        session_id=reviewer.get("session_id"),
        operation=_id(assignment.get("operation")),
        generation=assignment["generation"],
        owner_sha256=_canonical(owner),
        epic=place["epic"],
    )


def send(state, attempt, place, title, ready, prompt, release):
    """Use the qualified queue directly. The CLI omits the message identity."""
    from datetime import datetime, timezone

    expiry = datetime.strptime(attempt["send_expiry"], "%Y-%m-%dT%H:%M:%SZ").replace(
        tzinfo=timezone.utc
    )
    if "delivery" in state:
        expiry = min(expiry, datetime.fromtimestamp(state["delivery"]["lease_until"], timezone.utc))
    parent = attempt.get("parent_input")
    operation = dict(
        step="resume" if parent else "review",
        cwd=continuation.session_cwd(place),
        workspace=place["workspace_id"],
        title=title,
        messageId=_id(parent["id"] if parent else state["review_input"]),
        text=prompt,
        source={k: attempt[k] for k in ("provider", "model", "mode", "effort")},
        session=guidance._sha(state["recovery"]["session"]),
        seq=state["recovery"]["seq"],
        priorInput=attempt["ready_id"],
        error=None,
        last=_digest(ready["text"]),
        expiry=int(expiry.timestamp() * 1000),
    )
    if not parent:
        operation["reviewerSession"] = state["review_binding"]["session_id"]
    if _digest(prompt) != attempt["prompt_hash"]:
        raise ValueError("Changed assignment input.")
    result = continuation._native(attempt, operation, reserve=lambda: release)
    return result


def _start(state, evidence):
    binding = state["review_binding"]
    if state["review_input"] != evidence["input_id"]:
        raise ValueError("Mismatched review input.")
    return dict(
        source="paseo-direct",
        assignment_sha256=binding["assignment_sha256"],
        request_key=binding["request_key"],
        placement_id=binding["placement_id"],
        reviewer=evidence["reviewer"],
        input_id=evidence["input_id"],
        input_sha256=evidence["input_sha256"],
        turn_id=evidence["turn_id"],
        send_response_sha256=guidance._sha(state.get("review_send_sha256")),
        turn_readback_sha256=guidance._sha(evidence.get("turn_readback_sha256")),
    )


def review_start(project: str, goal: str, scope: str, assignment_id: str) -> dict:
    """Return an association only from an acknowledged send and independent turn."""
    from . import dispatch

    state = dispatch._read_state(project, goal, observe=True)
    if not state.get("review_required") or not state.get("reply_proof"):
        raise ValueError("No sealed, bound review.")
    start = _start(state, state["reply_proof"])
    evidence = _retained(state, goal, scope, assignment_id, start, _canonical(start))
    _check_source(project, goal, state, evidence)
    return start


def _check_source(project, goal, state, proof, read_result=None):
    if "terminal_commit_sha256" in proof:
        _recheck_commit(project, goal, state["recovery"]["watch"], proof, read_result)
    elif read_result is not None:
        raise ValueError("Native result retrieval requires a committed turn.")
    else:
        _registration(project, goal, state["recovery"]["watch"])


def _retained(state, goal, scope, assignment_id, start, association):
    if not state.get("review_required") or not state.get("review_binding"):
        raise ValueError("No bound review.")
    evidence = state.get("reply_proof")
    if not isinstance(evidence, dict) or state["scope"] != scope:
        raise ValueError("No matching retained observation.")
    body = dict(evidence)
    readback = body.pop("return_readback_sha256", None)
    sources = {"terminal_event_sha256", "terminal_commit_sha256"}.intersection(body)
    if len(sources) != 1:
        raise ValueError("Missing or ambiguous completion evidence.")
    guidance._sha(body[sources.pop()])
    guidance._sha(body.get("terminal_footer_sha256"))
    attempt = state["attempts"][-1]
    recovery = state.get("recovery") or {}
    if (
        state["phase"] != "accepted"
        or not recovery.get("watch")
        or readback != guidance._hash(body)
        or body["goal_id"] != goal
        or body["scope"] != scope
        or body["assignment_id"] != assignment_id
        or attempt["assignment_id"] != assignment_id
        or body["reviewer"]["native_id"] != attempt["agent_id"]
        or body["route_sha256"] != _route(attempt)
        or body["input_id"] != attempt["accepted_id"]
        or body["input_sha256"] != attempt["prompt_hash"]
        or body["session_sha256"] != recovery["session"]
        or recovery["attempts"]
    ):
        raise ValueError("Original review input changed.")
    fields = {
        "source",
        "assignment_sha256",
        "request_key",
        "reviewer",
        "placement_id",
        "input_id",
        "input_sha256",
        "turn_id",
        "send_response_sha256",
        "turn_readback_sha256",
    }
    if not isinstance(start, dict) or start.keys() != fields:
        raise ValueError("Incomplete review association.")
    guidance._sha(start["assignment_sha256"])
    _id(start["request_key"])
    _id(start["placement_id"])
    binding = state["review_binding"]
    if start != _start(state, evidence) or binding["session_id"] not in (
        None,
        evidence["reviewer"]["session_id"],
    ):
        raise ValueError("Wrong bound review.")
    if (
        _canonical(start) != association
        or start["source"] != "paseo-direct"
        or any(start[k] != evidence[k] for k in ("reviewer", "input_id", "input_sha256", "turn_id"))
        or len(
            {
                guidance._sha(start["send_response_sha256"]),
                guidance._sha(start["turn_readback_sha256"]),
                evidence["return_readback_sha256"],
            }
        )
        != 3
    ):
        raise ValueError("No matching review association.")

    return evidence


def _packet(evidence, association, result):
    if _digest(guidance._text(result)) != evidence["result_sha256"]:
        raise ValueError("Different review result.")
    return dict(
        source="paseo-direct",
        association_sha256=association,
        result=result,
        **{
            k: evidence[k]
            for k in (
                "reviewer",
                "input_id",
                "turn_id",
                "message_id",
                "result_sha256",
                "return_readback_sha256",
            )
        },
    )


def review_return(
    project: str,
    goal: str,
    scope: str,
    assignment_id: str,
    start: dict,
    association: str,
    read_result: Callable[[], str] | None = None,
    *,
    check_authority: Callable[[], bool | None] | None = None,
) -> dict:
    """Read the bound reply from a committed native turn or the receiver's own source.

    The native reader requires the owner to check the original grant before
    and after retrieval. The check must raise or return False on refusal.
    The receiver owns verification of the association, receipt and disposition.
    """
    from . import dispatch

    def observed(result=None):
        state = dispatch._read_state(project, goal, observe=True)
        proof = _retained(state, goal, scope, assignment_id, start, association)
        _check_source(project, goal, state, proof, result)
        return proof, state["recovery"]["watch"]

    def verify():
        if not callable(check_authority) or check_authority() is False:
            raise ValueError("Missing current review authority.")

    verify_grant = read_result is None or check_authority is not None
    if verify_grant:
        verify()
    if read_result is None:
        result = _ReviewResult()
        evidence, watch = observed(result)
        packet = _packet(evidence, association, result.text)
    else:
        evidence, watch = observed()
        packet = _packet(evidence, association, read_result())
    if observed() != (evidence, watch):
        raise ValueError("Different review observation.")
    if verify_grant:
        verify()
        _registration(project, goal, watch)
    return packet


def _registration(project: str, goal: str, watch: str) -> dict:
    path = guidance._state_file(guidance._sha(project), create=False)
    try:
        with guidance._read_ledger(path) as db:
            return _registered(db, goal, watch)
    except sqlite3.Error as exc:
        raise ValueError("Cannot confirm the original watch.") from exc


def _registered(db, goal, watch):
    rows = db.execute("SELECT request FROM supervised WHERE goal=?", (goal,)).fetchmany(2)
    if len(rows) != 1:
        raise ValueError("No unique current watch.")
    request = json.loads(rows[0][0])
    if (
        not isinstance(request, dict)
        or request.get("goal_id") != goal
        or guidance._hash(request) != watch
    ):
        raise ValueError("Review watch changed.")
    return request


def confirm_disposition(project, goal, scope, assignment_id, start, read_disposition):
    """Acknowledge the original owner's durable disposition, never issue a decision.

    The authorized workflow supplies its verified immutable audit and archived
    return under its own custody rules. Only their digests enter the fleet ledger.
    """
    from . import dispatch

    state = dispatch._read_state(project, goal, observe=True)
    digest = _verified_disposition(state, goal, scope, assignment_id, start, read_disposition)
    with guidance._history(project, wait=False) as db:
        row = db.execute("SELECT revision,body FROM dispatch WHERE goal=?", (goal,)).fetchone()
        if not row:
            raise ValueError("Missing original assignment.")
        current = json.loads(row[1])
        if row[0] != current.get("revision"):
            raise ValueError("Inconsistent review revision.")
        # A simultaneous exact confirmation can advance the revision only once.
        if "review_disposition" in state:
            if current != state or state["review_disposition"] != digest:
                raise ValueError("Review already changed.")
            return dict(recorded=False, disposition_sha256=digest)
        sealed = dict(state, review_disposition=digest, revision=state["revision"] + 1)
        if current == sealed:
            return dict(recorded=False, disposition_sha256=digest)
        if current != state:
            raise ValueError("Review already changed.")
        _registered(db, goal, current["recovery"]["watch"])
        db.execute(
            "UPDATE dispatch SET revision=?,body=? WHERE goal=?",
            (sealed["revision"], json.dumps(sealed, sort_keys=True), goal),
        )
    return dict(recorded=True, disposition_sha256=digest)


def _verified_disposition(state, goal, scope, assignment_id, start, read_disposition):
    if not state.get("review_required"):
        raise ValueError("No bound review.")
    association = _canonical(start)
    proof = _retained(state, goal, scope, assignment_id, start, association)
    record = read_disposition()
    if not isinstance(record, tuple) or len(record) != 2:
        raise ValueError("Missing owner records.")
    audit, returned = record
    if (
        not isinstance(audit, dict)
        or not isinstance(returned, dict)
        or returned != _packet(proof, association, returned.get("result"))
    ):
        raise ValueError("Owner return changed.")
    binding = state["review_binding"]
    linked = dict(
        assignment_sha256=binding["assignment_sha256"],
        association_sha256=association,
        return_evidence_sha256=_canonical(returned),
    )
    receipt = _canonical(
        dict(linked, message_id=proof["message_id"], result_sha256=proof["result_sha256"])
    )
    decision = audit.get("disposition")
    if (
        audit.get("phase") != "disposed"
        or type(audit.get("generation")) is not int
        or any(audit.get(k) != binding[k] for k in ("operation", "generation", "epic"))
        or _canonical(audit.get("owner")) != binding["owner_sha256"]
        or any(audit.get(k) != v for k, v in linked.items())
        or audit.get("receipt_sha256") != receipt
        or not isinstance(decision, dict)
        or decision.keys() != {"receipt_sha256", "decision", "next_disposition"}
        or decision["receipt_sha256"] != receipt
        or decision.get("decision") not in ("accept", "reject")
    ):
        raise ValueError("No matching terminal review disposition.")
    guidance._text(decision.get("next_disposition"))
    return _canonical(audit)

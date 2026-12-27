#!/usr/bin/env python3
"""Stand-in `gh` for integration tests: scripted responses, argv and env log."""
import json
import os
import signal
import sys
import time

signal.signal(signal.SIGINT, signal.SIG_DFL)

STATE = os.environ["FAKE_GH_STATE"]
LOG = os.environ["FAKE_GH_LOG"]
TOKENS = ("GH_TOKEN", "GITHUB_TOKEN", "COPILOT_GITHUB_TOKEN")


def read_state():
    try:
        with open(STATE, encoding="utf-8") as handle:
            value = json.load(handle)
        return value if isinstance(value, dict) else {}
    except (OSError, ValueError):
        return {}


def write_state(state):
    temporary = STATE + ".tmp"
    with open(temporary, "w", encoding="utf-8") as handle:
        json.dump(state, handle)
    os.replace(temporary, STATE)


def command_key(argv):
    if argv[:2] == ["auth", "status"]:
        return "auth status"
    if argv[:2] == ["pr", "list"]:
        state = "open"
        if "--state" in argv:
            index = argv.index("--state")
            if index + 1 < len(argv):
                state = argv[index + 1]
        return f"pr list {state}"
    if argv[:2] == ["pr", "view"]:
        if "--json" in argv:
            index = argv.index("--json")
            if index + 1 < len(argv) and argv[index + 1] == "state,url":
                return "pr view state"
        return "pr view"
    if argv[:2] == ["pr", "create"]:
        return "pr create"
    if argv[:2] == ["pr", "merge"]:
        return "pr merge"
    return " ".join(argv[:2])


argv = sys.argv[1:]
with open(LOG, "a", encoding="utf-8") as handle:
    handle.write(
        json.dumps(
            {
                "argv": argv,
                "env": {name: os.environ.get(name) for name in TOKENS},
                "cwd": os.getcwd(),
            }
        )
        + "\n"
    )

state = read_state()
key = command_key(argv)
queue = state.get(key)
if isinstance(queue, list) and queue:
    response = queue.pop(0)
    state[key] = queue
    if isinstance(response, dict) and isinstance(response.get("mutate"), dict):
        state.update(response["mutate"])
    write_state(state)
else:
    response = {}
    persistent = state.get("persistent")
    if isinstance(persistent, dict) and isinstance(persistent.get(key), dict):
        response = persistent[key]
    elif key == "auth status":
        response = {"exit": 1}
    elif key.startswith("pr list"):
        response = {"exit": 0, "stdout": "[]"}
    elif key == "pr view":
        response = {"exit": 1, "stderr": "not found"}
    elif key == "pr create":
        response = {"exit": 0, "stdout": "https://github.com/example/one/pull/1\n"}
    elif key == "pr merge":
        response = {"exit": 0}

exit_code = int(response.get("exit", 0))
stdout = response.get("stdout", "")
stderr = response.get("stderr", "")
sleep = float(response.get("sleep", 0))
if sleep > 0:
    time.sleep(sleep)
kill_signal = response.get("kill")
if kill_signal:
    os.kill(os.getpid(), int(kill_signal))
    sys.exit(0)
if stdout:
    sys.stdout.write(stdout)
if stderr:
    sys.stderr.write(stderr)
sys.stdout.flush()
sys.stderr.flush()
sys.exit(13 if exit_code < 0 else exit_code)

"""Checkpoint after an absent-file probe, with no live network or provider."""
import json
import subprocess
from unittest.mock import patch

import pytest

import test_fleet_reply as native
import test_fleet_watcher as watch
from kontor_fleet import dispatch as d

world, installed, enrolled, witnessed = watch.world, watch.installed, watch.enrolled, watch.witnessed
MARKER = "KONTOR_CHECKPOINT " + watch.delivery.GOAL
FIELDS = dict(goal_id=watch.delivery.GOAL, brief=watch.delivery.TITLE + "\nCreate sample.py.\n" + MARKER)
SOURCE = "def run():\n    return 1\n"


def calls(root):
    target = str(root / "sample.py")
    return [
        dict(type="tool_call", callId="one", name="read", status="failed",
             detail=dict(type="read", filePath=target),
             error=dict(type="tool.execution", message="File not found: " + target)),
        dict(type="tool_call", callId="two", name="write", status="completed",
             detail=dict(type="write", filePath=target, content=SOURCE),
             metadata=dict(truncated=False), error=None),
        dict(type="tool_call", callId="three", name="shell", status="completed",
             detail=dict(type="shell", output="OK\n",
                         command="python3 -B - <<'PY'\nimport sample\nassert sample.run() == 1\nPY"),
             metadata=dict(status="completed", truncated=False, exit=0), error=None),
    ]


def test_exact_module_and_checkout(tmp_path):
    root = tmp_path.resolve()

    def git(*args):
        return subprocess.check_output(["git", "-C", root, *args]).decode().strip()

    git("init", "-q", "-b", "test")
    git("-c", "user.name=Test", "-c", "user.email=test@example.org",
        "commit", "--allow-empty", "--no-gpg-sign", "-qm", "Base")
    place = dict(cwd=str(root), commit=git("rev-parse", "HEAD"))
    anchor, clean = d.continuation.snapshot(place)
    recovery = dict(watch="current", checkout=anchor, initial=clean, attempts=[])
    state = dict(watch_rechecks=True, watch_intent="current", recovery=recovery)
    tools = calls(root)
    rows = [{}, {}, dict(text=FIELDS["brief"]), *tools, native.answer(MARKER)]

    def verify():
        return d.continuation.created_checkpoint(state, FIELDS, place, rows)

    module = root / "sample.py"
    with pytest.raises(ValueError):
        verify()
    module.write_text(SOURCE)
    assert verify() == (d.continuation.pool_hash(tools), d.continuation.snapshot(place)[1])
    read, write, check = tools
    for obj, updates in (
        (state, dict(watch_intent="foreign")), (state, dict(watch_rechecks=False)),
        (state, dict(review_required=True)), (state, dict(initiator="guarded")),
        (recovery, dict(attempts=[{}])), (recovery, dict(initial="other")),
        (recovery, dict(checkout="other")), (FIELDS, dict(brief="Another task\n" + MARKER)),
        (read["error"], dict(message="Permission denied")), (write, dict(callId="one")),
        (write["detail"], dict(filePath="/other/sample.py")), (write["detail"], dict(content="other")),
        (write["metadata"], dict(truncated=True)), (check, dict(error={"message": "timeout"})),
        (check["detail"], dict(cwd="/other")), (check["detail"], dict(exitCode=1)),
        (check["metadata"], dict(exit=False)), (check["metadata"], dict(exit=1)),
        (check["metadata"], dict(truncated=True)), (check["metadata"], dict(status="running")),
        (check["detail"], dict(command="true")),
        (check["detail"], dict(command="python3 -B - <<'PY'\nimport other\nassert other.ok()\nPY")),
        (check["detail"], dict(command="python3 -B - <<'PY'\nimport sample\n# assert sample.run()\nPY")),
        (check["detail"], dict(command="python3 -B - <<'PY'\nimport sample\nassert True or sample.run()\nPY")),
        (check["detail"], dict(command=check["detail"]["command"] + "\ntrue\nPY")),
    ):
        with patch.dict(obj, updates), pytest.raises(ValueError):
            verify()
    for changed in (rows[:-2] + rows[-1:], rows[:3] + tools[::-1] + rows[-1:],
                    rows + [native.answer("Done")], rows[:-1] + [native.answer("KONTOR_HANDOFF test-1")]):
        with pytest.raises((KeyError, ValueError)):
            d.continuation.created_checkpoint(state, FIELDS, place, changed)
    other = root / "foreign"
    other.write_text(SOURCE)
    with pytest.raises(ValueError):
        verify()
    module.unlink()
    module.symlink_to(other)
    with pytest.raises(ValueError):
        verify()


@pytest.mark.parametrize("mode", ["live", "missed", "committed", "changed", "different_turn"])
def test_native_trace_is_required(mode):
    client = native.NativeReply()
    try:
        client.setUp()
        state, labels, place = client.state(), client.a["seat"]["labels"], client.owner.placement
        attempt = state["attempts"][-1]
        attempt["accepted_id"] = "task"
        client.inputs[2]["text"] = FIELDS["brief"] + "\n\nReturn evidence."
        attempt["prompt_hash"] = d._sha(client.inputs[2]["text"])
        state["recovery"]["initial"] = d._sha("")
        tools = calls(client.owner.cwd)

        def change(doc):
            first = doc["page"]["entries"][3]
            if mode == "changed":
                first["item"]["callId"] = "another"
            elif mode == "different_turn":
                first["turnId"] = "different"

        if mode == "committed":
            client.committed(body=MARKER, tools=tools)
        else:
            client.write(*tools, native.answer(MARKER), alter=change)
        rows = client.a["rows"]
        terminal = None
        if mode not in ("missed", "committed"):
            terminal = d.reply.wait(state, attempt, labels, rows, 3)
            assert terminal
        with patch.object(d.continuation, "snapshot", return_value=("anchor", "partial")):
            creation = d.continuation.created_checkpoint(state, FIELDS, place, rows)

        def proof():
            return d.reply.proof(state, attempt, place, watch.delivery.TITLE, labels, rows,
                                 terminal=terminal, creation=creation)

        if mode in ("live", "committed"):
            result = proof()
            assert ("terminal_event_sha256" if mode == "live" else "terminal_commit_sha256") in result
            assert "sample.py" not in json.dumps(result)
        else:
            with pytest.raises(ValueError):
                proof()
        assert "reply_proof" not in client.state()
        assert not (client.cli / "requests").exists()
    finally:
        client.doCleanups()


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
@pytest.mark.parametrize("change", ["none", "changed_tool", "changed_work", "race"])
def test_restart_and_exactly_one_resume(installed, witnessed, change):
    job, _ = installed
    client = witnessed
    rows = client.a["rows"]
    rows[3:] = calls(client.cwd)

    def snapshot(place, *, created=None):
        if created:
            assert created == (client.cwd / "sample.py", SOURCE)
            return "checkout", "partial"
        return "checkout", client.work

    # Unwind before the fixture's own snapshot replacement.
    client.enterContext(patch.object(d.continuation, "snapshot", snapshot))
    if change == "race":
        client.work = "different"
        assert client.deliver(supervise=True)["status"] == "held"
        assert not client.sent
        return
    state = watch.lose_owner(client)
    assert state["checkpoint_proof"]["work"] == "partial"
    assert not state["recovery"]["attempts"] and "reply_proof" not in state
    if change == "changed_tool":
        rows[3]["callId"] = "other"
    if change == "changed_work":
        client.work = "other"
    job.tick()
    job.tick()
    after = d._read_state(client.project, watch.delivery.GOAL, observe=True)
    if change == "none":
        assert len(client.sent) == len(after["recovery"]["attempts"]) == 1
        assert after["recovery"]["attempts"][0]["reason"] == "checkpoint"
        assert "checkpoint_proof" not in after
    else:
        assert not client.sent and state == after
    assert len(client.agents) == len(client.sends) == 1

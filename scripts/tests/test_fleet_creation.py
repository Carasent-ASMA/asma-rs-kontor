"""Checkpoint after an absent-file probe, with no live network or provider."""
import json
import os
import py_compile
import subprocess
import sys
from pathlib import Path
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
             detail=dict(type="shell", cwd=str(root), output="OK\n",
                         command="python3 -B -E - <<'PY'\nimport sample\nassert sample.run() == 1\nPY"),
             metadata=dict(status="completed", truncated=False, exit=0), error=None),
    ]


@pytest.fixture
def checkout(tmp_path):
    root = tmp_path.resolve() / "checkout"
    root.mkdir()

    def git(*args):
        return subprocess.check_output(["git", "-C", root, *args]).decode().strip()

    git("init", "-q", "-b", "test")
    git("-c", "user.name=Test", "-c", "user.email=test@example.org",
        "commit", "--allow-empty", "--no-gpg-sign", "-qm", "Base")
    return dict(cwd=str(root), commit=git("rev-parse", "HEAD"))


def test_exact_module_and_checkout(tmp_path, checkout):
    root = tmp_path.resolve() / "checkout"
    place = checkout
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
    assert verify() == d.continuation.Creation(
        d.continuation.pool_hash(tools), d.continuation.snapshot(place)[1], (module, SOURCE)
    )
    read, write, check = tools
    for obj, updates in (
        (state, dict(watch_intent="foreign")), (state, dict(watch_rechecks=False)),
        (state, dict(review_required=True)), (state, dict(initiator="guarded")),
        (recovery, dict(attempts=[{}])), (recovery, dict(initial="other")),
        (recovery, dict(checkout="other")), (FIELDS, dict(brief="Another task\n" + MARKER)),
        (read, dict(status="completed")), (write, dict(status="running")),
        (write, dict(error={"message": "interrupted"})), (check, dict(status="failed")),
        (read["error"], dict(message="Permission denied")), (write, dict(callId="one")),
        (write["detail"], dict(filePath="/other/sample.py")), (write["detail"], dict(content="other")),
        (write["metadata"], dict(truncated=True)), (check, dict(error={"message": "timeout"})),
        (check["detail"], dict(cwd="/other")), (check["detail"], dict(exitCode=1)),
        (check["metadata"], dict(exit=False)), (check["metadata"], dict(exit=1)),
        (check["metadata"], dict(truncated=True)), (check["metadata"], dict(status="running")),
        (check["detail"], dict(command="true")),
        (check["detail"], dict(command="python3 -B -E - <<'PY'\nimport other\nassert other.ok()\nPY")),
        (check["detail"], dict(command="python3 -B -E - <<'PY'\nimport sample\n# assert sample.run()\nPY")),
        (check["detail"], dict(command="python3 -B -E - <<'PY'\nimport sample\nassert True or sample.run()\nPY")),
        (check["detail"], dict(command=check["detail"]["command"] + "\ntrue\nPY")),
    ):
        with patch.dict(obj, updates), pytest.raises(ValueError):
            verify()
    for changed in (rows[:-2] + rows[-1:], rows[:3] + tools[::-1] + rows[-1:],
                    rows + [native.answer("Done")], rows[:-1] + [native.answer("KONTOR_HANDOFF test-1")]):
        with pytest.raises((KeyError, ValueError)):
            d.continuation.created_checkpoint(state, FIELDS, place, changed)
    for extra in (
        dict(type="user_message", messageId="other", text="New request"),
        dict(check, callId="extra"), dict(type="plugin"), native.answer("[System Error] error"),
    ):
        with pytest.raises(ValueError):
            d.continuation.created_checkpoint(state, FIELDS, place, rows[:5] + [extra] + rows[5:])
    with patch.dict(check["detail"]):
        del check["detail"]["cwd"]
        with pytest.raises(ValueError):
            verify()
    other = root / "foreign"
    other.write_text(SOURCE)
    with pytest.raises(ValueError):
        verify()
    other = other.rename(tmp_path / "outside")
    for collision in ("sample", "sample.cpython.so"):
        folder = root / collision
        folder.mkdir()
        # Ignored files are absent from Git status but can shadow an import.
        (root / ".git/info/exclude").write_text(collision + "/\n")
        with pytest.raises(ValueError, match="Ambiguous module"):
            verify()
        folder.rmdir()
    builtin = module.rename(root / "time.py")
    with pytest.raises(ValueError, match="Ambiguous module"):
        d.continuation.snapshot(place, created=(builtin, SOURCE))
    builtin.unlink()
    module.symlink_to(other)
    with pytest.raises(ValueError, match="needs reconciliation"):
        verify()
    module.unlink()
    module.hardlink_to(other)
    with pytest.raises(ValueError, match="Created file changed"):
        verify()


@pytest.mark.parametrize("script", [
    "sample.run = lambda: 1\nassert sample.run() == 1",
    "globals()['sample'] = 1\nassert sample.run() == 1",
    "__import__('sys').modules['sample'] = fake\nassert sample.run() == 1",
    "x = exit()\nassert sample.run() == 1",
    "assert sample.run() == 2, exit()",
    "assert sample.run() == exit()",
    "assert sample.run(exit())",
    "assert sample.run() == 1\nexit(0)",
    "assert sample.run() == 1\nassert True",
    "assert sample.run() == 1\nsample.run = None",
    "assert sample.run() == 1\ntry:\n    exit()\nexcept Exception:\n    pass",
])
def test_reject_unverified_script(script):
    command = "python3 -B -E - <<'PY'\nimport sample\n" + script + "\nPY"
    assert not d.continuation._module_check(command, "sample")


def test_partial_script_checks_every_statement():
    command = """python3 -B -E - <<'PY'
import sample
key = "entry"
items = [{"key": key, "accepted": True}, {"key": "other"}]
assert sample.run(key, []) == "empty"
assert sample.run(key, items[:1]) == "first"
try:
    sample.run(key, items)
except NotImplementedError:
    print("pending")
else:
    raise AssertionError("unexpected")
PY"""
    assert d.continuation._module_check(command, "sample")
    for before, after in (
        ("NotImplementedError", "Exception"), ("items[:1]", "items[exit()]"),
        ('print("pending")', "exit()"), ('raise AssertionError("unexpected")', "pass"),
    ):
        assert not d.continuation._module_check(command.replace(before, after), "sample")


def test_optimization_belongs_to_worker_not_observer(tmp_path, monkeypatch):
    monkeypatch.delenv("PYTHONOPTIMIZE", raising=False)
    env = dict(os.environ, PYTHONOPTIMIZE="1")
    (tmp_path / "sample.py").write_text(SOURCE.replace("return 1", "return 2"))
    script = "import sample\nassert sample.run() == 1\n"
    for flags, expected in (([], 0), (["-E"], 1)):
        result = subprocess.run([sys.executable, "-B", *flags, "-"], cwd=tmp_path,
                                env=env, input=script, text=True, capture_output=True)
        assert result.returncode == expected
        if expected:
            assert "AssertionError" in result.stderr
    bare = "python3 -B - <<'PY'\n" + script + "PY"
    assert not d.continuation._module_check(bare, "sample")
    assert d.continuation._module_check(bare.replace("-B - ", "-B -E - "), "sample")


def test_ignored_cached_code_can_pass_for_different_source(checkout):
    root = Path(checkout["cwd"])
    (root / ".git/info/exclude").write_text("__pycache__\n")
    module = root / "sample.py"
    module.write_text(SOURCE)
    stamp = module.stat().st_mtime_ns
    py_compile.compile(str(module), doraise=True,
                       invalidation_mode=py_compile.PycInvalidationMode.TIMESTAMP)
    changed = SOURCE.replace("return 1", "return 2")
    module.unlink()
    module.write_text(changed)
    os.utime(module, ns=(stamp, stamp))
    # -B prevents writes. The child can still import old code from the cache.
    subprocess.run([sys.executable, "-B", "-E", "-"], cwd=root, check=True,
                   input="import sample\nassert sample.run() == 1\n", text=True)
    with pytest.raises(ValueError, match="cache"):
        d.continuation.snapshot(checkout, created=(module, changed))
    cache = root / "__pycache__"
    entry, = cache.glob("sample.*.pyc")
    entry.rename(cache / "other.cpython.pyc")
    d.continuation.snapshot(checkout, created=(module, changed))
    outside = cache.rename(root.parent / "other")
    cache.symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError, match="cache"):
        d.continuation.snapshot(checkout, created=(module, changed))


def test_opencode_requires_explicit_matching_workdir(monkeypatch):
    """Exercise both real SDK comparison and read-only provider command shapes."""
    client = native.NativeReply()
    sid = "ses_00000000000000000000000000"
    monkeypatch.setattr(native, "SESSION", sid)
    try:
        client.setUp()
        client.a["info"]["Provider"] = "opencode"
        command = client.cli / "opencode"
        command.write_text("#!" + sys.executable + "\n" + """
import json, sys
from pathlib import Path
data = json.loads(Path("raw.json").read_text())
sid = "ses_00000000000000000000000000"
if sys.argv[1:] == ["api", "session.get", "--param", "sessionID=" + sid]:
    print(json.dumps(data["response"]))
elif sys.argv[1:] == ["api", "GET", "/api/session/" + sid + "/message?limit=16&order=desc"]:
    print(json.dumps({"data": data["rows"]}))
else:
    sys.exit(1)
""")
        command.chmod(0o700)
        monkeypatch.setenv("PATH", str(client.cli) + os.pathsep + os.environ["PATH"])
        state, labels, place = client.state(), client.a["seat"]["labels"], client.owner.placement
        attempt = state["attempts"][-1]
        attempt.update(accepted_id="task", provider="opencode")
        client.inputs[2]["text"] = FIELDS["brief"] + "\n\nReturn evidence."
        attempt["prompt_hash"] = d._sha(client.inputs[2]["text"])
        state["recovery"]["initial"] = d._sha("")
        tools = calls(client.owner.cwd)
        shell = tools[-1]
        del shell["detail"]["cwd"]
        shell["metadata"]["shellID"] = "sh_unique"
        client.write(*tools, native.answer(MARKER))
        rows = client.a["rows"]
        terminal = d.reply.wait(state, attempt, labels, rows, 3)
        assert terminal
        with patch.object(d.continuation, "snapshot", return_value=("anchor", "partial")):
            creation = d.continuation.created_checkpoint(state, FIELDS, place, rows)
        raw = [dict(type="tool", id=t["callId"], name=t["name"]) for t in tools]
        used = dict(command=shell["detail"]["command"], workdir=place["cwd"])
        raw[-1]["state"] = dict(status="completed", input=used, metadata=dict(shell["metadata"]))
        session = dict(id=sid, location=dict(directory=place["cwd"]))
        user = dict(type="user", text=client.inputs[2]["text"])
        timeline = [dict(type="idle"), dict(type="assistant", content=raw), user]

        # v2.6.4 session.get wraps the session. Older clients return it directly.
        def proof(response=None):
            if response is None:
                response = {"data": session}
            (client.cli / "raw.json").write_text(json.dumps(dict(response=response, rows=timeline)))
            return d.reply.proof(state, attempt, place, watch.delivery.TITLE, labels, rows,
                                 terminal=terminal, creation=creation)

        assert "terminal_event_sha256" in proof()
        assert proof(session) == proof()
        for invalid in ({"data": None}, dict(session, data=session), {"data": session, "error": "failed"}):
            with pytest.raises(ValueError):
                proof(invalid)
        for obj, updates in (
            (session, dict(id="other")), (session, dict(location=dict(directory="/other"))),
            (user, dict(text="other")), (raw[0], dict(id="another")),
            (raw[-1], dict(id="another")), (used, dict(workdir="/other")),
            (used, dict(command="true")), (raw[-1]["state"]["metadata"], dict(exit=1)),
        ):
            with patch.dict(obj, updates), pytest.raises(ValueError):
                proof()
        with patch.dict(used):
            del used["workdir"]
            with pytest.raises(ValueError):
                proof()
        command.write_text("#!" + sys.executable + "\nraise SystemExit(1)\n")
        with pytest.raises(ValueError):
            proof()
        assert not (client.cli / "requests").exists()
    finally:
        client.doCleanups()


@pytest.mark.parametrize("mode", [
    "live", "missed", "committed", "changed", "different_turn", "progress", "changed_progress",
])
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
        if mode in ("progress", "changed_progress"):
            tools.insert(2, native.answer("Checking the file.", "progress"))

        def change(doc):
            first = doc["page"]["entries"][3]
            if mode == "changed":
                first["item"]["callId"] = "another"
            elif mode == "different_turn":
                first["turnId"] = "different"
            elif mode == "changed_progress":
                doc["page"]["entries"][5]["item"]["text"] = "Changed transcript."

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

        if mode in ("live", "committed", "progress"):
            result = proof()
            assert ("terminal_commit_sha256" if mode == "committed" else "terminal_event_sha256") in result
            assert "sample.py" not in json.dumps(result)
        else:
            with pytest.raises(ValueError):
                proof()
        assert "reply_proof" not in client.state()
        assert not (client.cli / "requests").exists()
    finally:
        client.doCleanups()


def prepare(client):
    rows = client.a["rows"]
    rows[3:] = calls(client.cwd)

    def snapshot(place, *, created=None):
        if created:
            assert created == (client.cwd / "sample.py", SOURCE)
            return "checkout", "partial"
        return "checkout", client.work

    # Unwind before the fixture's own snapshot replacement.
    client.enterContext(patch.object(d.continuation, "snapshot", snapshot))


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
@pytest.mark.parametrize("change", [
    "none", "committed", "changed_tool", "changed_work", "race", "progress", "changed_progress",
])
def test_restart_and_exactly_one_resume(installed, witnessed, change):
    job, _ = installed
    client = witnessed
    prepare(client)
    rows = client.a["rows"]
    if change in ("progress", "changed_progress"):
        rows.insert(5, native.answer("Checking the file.", "progress"))
    if change == "committed":
        rows.append(native.answer(MARKER, "checkpoint"))
        client.a["info"]["Status"] = client.a["seat"]["status"] = "idle"
        client.page["committed"] = d._sha("commit")
    if change == "race":
        client.work = "different"
        assert client.deliver(supervise=True)["status"] == "held"
        assert not client.sent
        return
    state = watch.lose_owner(client)
    assert state["checkpoint_proof"]["work"] == "partial"
    assert not state["recovery"]["attempts"] and "reply_proof" not in state
    if change == "changed_progress":
        rows[5]["text"] = "A different message."
    if change == "changed_tool":
        rows[3]["callId"] = "other"
    if change == "changed_work":
        client.work = "other"
    job.tick()
    job.tick()
    after = d._read_state(client.project, watch.delivery.GOAL, observe=True)
    if change == "committed":
        assert "terminal_commit_sha256" in state["checkpoint_proof"]["observation"]
    if change in ("none", "committed", "progress"):
        assert len(client.sent) == len(after["recovery"]["attempts"]) == 1
        assert after["recovery"]["attempts"][0]["reason"] == "checkpoint"
        assert "checkpoint_proof" not in after
    else:
        assert not client.sent and state == after
    assert len(client.agents) == len(client.sends) == 1


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
@pytest.mark.parametrize("change", ["turn", "history", "work", "reply", "grant", "late"])
def test_created_checkpoint_rechecks_authority_and_inputs(installed, witnessed, change):
    prepare(witnessed)
    watch.assert_changed_evidence_rejected(installed, witnessed, change, [])


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
def test_created_checkpoint_revoked(installed, witnessed):
    prepare(witnessed)
    watch.assert_revoke_prevents_send(installed, witnessed, [])


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
def test_created_checkpoint_expired(installed, witnessed):
    prepare(witnessed)
    job, _ = installed
    state = watch.lose_owner(witnessed)
    with patch.object(d, "_deadline", side_effect=d.DispatchError("expired")):
        assert job.tick()[0]["status"] == "expired"
    assert not witnessed.sent
    assert d._read_state(witnessed.project, watch.delivery.GOAL, observe=True) == state


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
def test_created_checkpoint_uncertain(installed, witnessed):
    prepare(witnessed)
    job, _ = installed
    state = watch.lose_owner(witnessed, "resuming")
    assert len(state["recovery"]["attempts"]) == 1
    for _ in range(2):
        assert job.tick()[0]["status"] == "resume_unconfirmed"
    assert not witnessed.sent and not witnessed.calls


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
def test_legacy_worker_assertion_cannot_admit_a_resume(installed, witnessed):
    prepare(witnessed)
    check = witnessed.a["rows"][-1]["detail"]
    check["command"] = check["command"].replace("-B -E -", "-B -")
    assert witnessed.deliver(supervise=True)["status"] == "history_unconfirmed"
    job, _ = installed
    job.tick()
    state = d._read_state(witnessed.project, watch.delivery.GOAL, observe=True)
    assert not witnessed.sent and not state["recovery"]["attempts"]
    assert "checkpoint_proof" not in state and "reply_proof" not in state


@pytest.mark.parametrize("witnessed", ["CREATED"], indirect=True)
@pytest.mark.parametrize("boundary", ["reservation", "release"])
def test_creation_still_requires_a_single_link_at_release(witnessed, boundary):
    prepare(witnessed)
    module = witnessed.cwd / "sample.py"
    module.write_text(SOURCE)
    other = witnessed.cwd.parent / "outside"
    original = d.continuation.snapshot

    def snapshot(place, *, created=None):
        if created and module.stat().st_nlink != 1:
            raise ValueError("Created file changed.")
        return original(place, created=created)

    def check(*args, reserve):
        if boundary == "reservation":
            other.hardlink_to(module)
            reserve()
            pytest.fail("Reserved after a second link appeared.")
        confirm = reserve()
        other.hardlink_to(module)
        with pytest.raises(ValueError, match="Created file changed"):
            confirm()
        return {"withheld": True}

    with patch.object(d.continuation, "snapshot", snapshot), patch.object(
        d.continuation, "native_resume", check
    ):
        if boundary == "reservation":
            with pytest.raises(ValueError, match="Created file changed"):
                witnessed.deliver(supervise=True)
        else:
            assert witnessed.deliver(supervise=True)["reason"] == "changed_before_send"
    state = d._read_state(witnessed.project, watch.delivery.GOAL, observe=True)
    assert "checkpoint_proof" in state and not state["recovery"]["attempts"]
    assert not witnessed.sent

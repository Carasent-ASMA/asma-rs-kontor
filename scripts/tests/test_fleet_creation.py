"""Checkpoint after an absent-file probe, with no live network or provider."""
import json
import os
import py_compile
import shutil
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
                         command="python3 -B -E -S - <<'PY'\nimport sample\nassert sample.run() == 1\nprint('OK')\nPY"),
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


@pytest.mark.parametrize("marker", [True, False])
def test_early_exit_is_not_a_completed_check(checkout, marker):
    root = Path(checkout["cwd"])
    anchor, clean = d.continuation.snapshot(checkout)
    recovery = dict(watch="registered", checkout=anchor, initial=clean, attempts=[])
    state = dict(watch_rechecks=True, watch_intent="registered", recovery=recovery)
    tools = calls(root)
    source = "def run():\n    raise SystemExit(0)\n"
    (root / "sample.py").write_text(source)
    tools[1]["detail"]["content"] = source
    shell = tools[-1]["detail"]
    if not marker:
        shell["command"] = shell["command"].replace("print('OK')\n", "")
    script = shell["command"].split("\n", 1)[1].removesuffix("PY")
    result = subprocess.run([sys.executable, "-B", "-E", "-S", "-"], input=script, cwd=root,
                            capture_output=True, text=True, check=True)
    assert result.stdout == result.stderr == ""
    shell["output"] = result.stdout
    rows = [{}, {}, dict(text=FIELDS["brief"]), *tools, native.answer(MARKER)]
    with pytest.raises(ValueError, match="Incomplete creation evidence"):
        d.continuation.created_checkpoint(state, FIELDS, checkout, rows)


@pytest.mark.parametrize("source", [
    'print("OK")\nraise SystemExit(0)\n',
    'import os\nos.write(1, b"OK\\n")\nos._exit(0)\n',
    'def run():\n    print("OK")\n    raise SystemExit(0)\n',
    'def run():\n    import os\n    print("OK", flush=True)\n    os._exit(0)\n',
    'def run():\n    f = print\n    f("OK")\n    raise SystemExit\n',
])
def test_module_cannot_report_its_own_success(checkout, source):
    root = Path(checkout["cwd"])
    anchor, clean = d.continuation.snapshot(checkout)
    state = dict(watch_rechecks=True, watch_intent="registered",
                 recovery=dict(watch="registered", checkout=anchor, initial=clean, attempts=[]))
    (root / "sample.py").write_text(source)
    tools = calls(root)
    tools[1]["detail"]["content"] = source
    detail = tools[-1]["detail"]
    script = detail["command"].split("\n", 1)[1].removesuffix("PY")
    result = subprocess.run([sys.executable, "-B", "-E", "-S", "-"], input=script, cwd=root,
                            capture_output=True, text=True, check=True)
    assert result.stdout == detail["output"] == "OK\n" and not result.stderr
    rows = [{}, {}, dict(text=FIELDS["brief"]), *tools, native.answer(MARKER)]
    with pytest.raises(ValueError):
        d.continuation.created_checkpoint(state, FIELDS, checkout, rows)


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
        (check["detail"], dict(command="true")), (check["detail"], dict(output="changed\n")),
        (check["detail"], dict(output="OK\nunexpected\n")),
        (check["detail"], dict(command=check["detail"]["command"].replace("'OK'", "''"), output="\n")),
        (check["detail"], dict(command="python3 -B -E -S - <<'PY'\nimport other\nassert other.ok()\nPY")),
        (check["detail"], dict(command="python3 -B -E -S - <<'PY'\nimport sample\n# assert sample.run()\nPY")),
        (check["detail"], dict(command="python3 -B -E -S - <<'PY'\nimport sample\nassert True or sample.run()\nPY")),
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
        for provider in ("codex", "claude"):
            with patch.dict(state, attempts=[dict(provider=provider)]), pytest.raises(ValueError):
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
    module.unlink()
    module.write_text(SOURCE)
    with patch.dict(state, attempts=[dict(provider="opencode", reuse={})]), \
            pytest.raises(ValueError, match="Reused seat"):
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
    command = "python3 -B -E -S - <<'PY'\nimport sample\n" + script + "\nprint('OK')\nPY"
    assert not d.continuation._module_check(command, "sample", "OK\n")


def test_partial_script_checks_every_statement():
    command = """python3 -B -E -S - <<'PY'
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
    assert d.continuation._module_check(command, "sample", "pending\n")
    assert not d.continuation._module_check(command, "sample", "")
    for before, after in (
        ("NotImplementedError", "Exception"), ("items[:1]", "items[exit()]"),
        ('print("pending")', "exit()"), ('raise AssertionError("unexpected")', "pass"),
    ):
        assert not d.continuation._module_check(command.replace(before, after), "sample", "pending\n")


def test_optimization_belongs_to_worker_not_observer(tmp_path, monkeypatch):
    monkeypatch.delenv("PYTHONOPTIMIZE", raising=False)
    env = dict(os.environ, PYTHONOPTIMIZE="1")
    (tmp_path / "sample.py").write_text(SOURCE.replace("return 1", "return 2"))
    script = "import sample\nassert sample.run() == 1\nprint('OK')\n"
    for flags, expected in (([], 0), (["-E"], 1), (["-E", "-S"], 1)):
        result = subprocess.run([sys.executable, "-B", *flags, "-"], cwd=tmp_path,
                                env=env, input=script, text=True, capture_output=True)
        assert result.returncode == expected
        if expected:
            assert "AssertionError" in result.stderr
    bare = "python3 -B - <<'PY'\n" + script + "PY"
    assert not d.continuation._module_check(bare, "sample", "OK\n")
    assert not d.continuation._module_check(bare.replace("-B - ", "-B -E - "), "sample", "OK\n")
    assert d.continuation._module_check(
        bare.replace("-B - ", "-B -E -S - "), "sample", "OK\n"
    )


def test_site_startup_hook_cannot_forge_check(tmp_path):
    (tmp_path / "sample.py").write_text(SOURCE)
    python = shutil.which("python3")
    assert python
    version = subprocess.check_output(
        [python, "-c", "import sys; print(f'{sys.version_info.major}.{sys.version_info.minor}')"],
        text=True,
    ).strip()
    for relative in (
        f"Library/Python/{version}/lib/python/site-packages/usercustomize.py",
        f".local/lib/python{version}/site-packages/usercustomize.py",
    ):
        hook = tmp_path / relative
        hook.parent.mkdir(parents=True, exist_ok=True)
        hook.write_text('import os\nos.write(1, b"FORGED\\n")\nos._exit(0)\n')
    env = dict(os.environ, HOME=str(tmp_path))
    script = "import sample\nassert sample.run() == 1\nprint('OK')\n"
    old = subprocess.run(
        [python, "-B", "-E", "-"], cwd=tmp_path, env=env, input=script,
        text=True, capture_output=True, check=True,
    )
    assert old.stdout == "FORGED\n"
    new = subprocess.run(
        [python, "-B", "-E", "-S", "-"], cwd=tmp_path, env=env, input=script,
        text=True, capture_output=True, check=True,
    )
    assert new.stdout == "OK\n" and not new.stderr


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
    subprocess.run([sys.executable, "-B", "-E", "-S", "-"], cwd=root, check=True,
                   input="import sample\nassert sample.run() == 1\n", text=True)
    with pytest.raises(ValueError, match="cache"):
        d.continuation.snapshot(checkout, created=(module, changed))
    cache = root / "__pycache__"
    entry, = cache.glob("sample.*.pyc")
    entry = entry.rename(cache / "other.cpython.pyc")
    with pytest.raises(ValueError, match="ignored"):
        d.continuation.snapshot(checkout, created=(module, changed))
    entry.unlink()
    cache.rmdir()
    d.continuation.snapshot(checkout, created=(module, changed))
    outside = root.parent / "other"
    outside.mkdir()
    cache.symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError, match="cache"):
        d.continuation.snapshot(checkout, created=(module, changed))


def resume_intent(state, labels, rows, proof, creation):
    created = d.continuation.CreatedResume(
        proof, labels, state["recovery"]["seq"],
        (rows[0]["messageId"], d._sha(rows[0]["text"])), creation.trace,
    )
    resume = dict(
        id="62b5b1e1-ad2a-4479-98c8-999cb2eef45a", session=proof["session_sha256"],
        prior_input=proof["input_id"], last=proof["result_sha256"], error=None,
        expiry=4102444800000,
    )
    message = d.continuation.instruction({"message_id": resume["prior_input"]}, "nonce")
    record = dict(resume=resume, nonce="nonce", seq=proof["through"],
                  prompt_hash=d._sha(message), reason="checkpoint")
    return created, record


@pytest.mark.parametrize("projected,arrival", [
    (False, None), (True, None), (True, "empty"), (True, "queued"),
])
def test_opencode_requires_explicit_matching_workdir(monkeypatch, projected, arrival):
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
    if Path("reserved").exists():
        # A new message arrives while the provider corroborates the workdir.
        if data["arrival"] == "queued":
            page = Path("page.json")
            page.write_text(json.dumps(dict(json.loads(page.read_text()), queue=[{"id": "new"}])))
        Path("corroborated").touch(exist_ok=False)
    print(json.dumps({"data": data["rows"]}))
else:
    sys.exit(1)
""")
        command.chmod(0o700)
        monkeypatch.setenv("PATH", str(client.cli) + os.pathsep + os.environ["PATH"])
        state, labels, place = client.state(), client.a["seat"]["labels"], client.owner.placement
        attempt = state["attempts"][-1]
        client.a["info"]["Model"] = "fixture/example"
        attempt.update(accepted_id="task", provider="opencode", model="fixture/example")
        client.inputs[2]["text"] = FIELDS["brief"] + "\n\nReturn evidence."
        attempt["prompt_hash"] = d._sha(client.inputs[2]["text"])
        state["recovery"]["initial"] = d._sha("")
        tools = calls(client.owner.cwd)
        shell = tools[-1]
        del shell["detail"]["cwd"]
        if projected:
            # The current SDK publishes a local owner socket and omits both
            # the legacy export and the optional shell ID.
            modules = client.cli / "node_modules/@getpaseo"
            daemon = modules / "server/fixture.js"
            daemon.write_text(daemon.read_text().replace(
                'serverId:"host"', 'serverId:"host",ownerEndpoint:"/tmp/fixture.sock"'
            ).replace("export const readLocalCredentialForTarget=()=>undefined;", ""))
            sdk = modules / "client/fixture.js"
            sdk.write_text(sdk.read_text().replace(
                "function createHostClient(){",
                'function createHostClient(target,options){'
                'if(target!=="/tmp/fixture.sock" || "localCredential" in options) throw Error();',
            ))
        else:
            shell["metadata"]["shellID"] = "sh_unique"
        client.write(*tools, native.answer(MARKER))
        rows = client.a["rows"]
        terminal = d.reply.wait(state, attempt, labels, rows, 3)
        assert terminal
        with patch.object(d.continuation, "snapshot", return_value=("anchor", "partial")):
            creation = d.continuation.created_checkpoint(state, FIELDS, place, rows)
        raw = [dict(type="tool", id=t["callId"], name=t["name"]) for t in tools]
        used = dict(command=shell["detail"]["command"], workdir=place["cwd"])
        raw[-1]["state"] = dict(status="completed", input=used, metadata=dict(shell["metadata"]),
                                content=[dict(type="text", text=shell["detail"]["output"])])
        path = tools[0]["detail"]["filePath"]
        raw[0]["state"] = dict(status="error", input=dict(path=path), error=tools[0]["error"])
        raw[1]["state"] = dict(status="completed", input=dict(path=path, content=SOURCE))
        model = dict(providerID="fixture", id="example", variant=attempt["effort"])
        session = dict(id=sid, location=dict(directory=place["cwd"]), model=model)
        user = dict(type="user", text=client.inputs[2]["text"], metadata=dict(paseoClientMessageId="task"))
        answer = dict(type="assistant", content=[dict(type="text", text=MARKER)], model=model,
                      agent=attempt["mode"], finish="stop", id="return")
        actions = dict(answer, id="actions", content=raw, finish="tool-calls")
        timeline = [dict(type="idle", outcome="succeeded"), answer, actions, user]

        # v2.6.4 session.get wraps the session. Older clients return it directly.
        def proof(response=None):
            if response is None:
                response = {"data": session}
            raw_page = dict(response=response, rows=timeline, arrival=arrival)
            (client.cli / "raw.json").write_text(json.dumps(raw_page))
            return d.reply.proof(state, attempt, place, watch.delivery.TITLE, labels, rows,
                                 terminal=terminal, creation=creation)

        observed = proof()
        assert "terminal_event_sha256" in observed
        if arrival:
            created, record = resume_intent(state, labels, rows, observed, creation)
            result = d.continuation.native_resume(
                attempt, place, watch.delivery.TITLE, record, created=created,
                reserve=lambda: (client.cli / "reserved").touch(exist_ok=False),
            )
            assert (client.cli / "corroborated").exists()
            requests = client.cli / "requests"
            if arrival == "queued":
                assert result == {"withheld": True}
                assert not requests.exists()
            else:
                request, = requests.read_text().splitlines()
                assert json.loads(request)["options"]["messageId"] == record["resume"]["id"]
            return
        assert proof(session) == proof()
        for invalid in ({"data": None}, dict(session, data=session), {"data": session, "error": "failed"}):
            with pytest.raises(ValueError):
                proof(invalid)
        for obj, updates in (
            (session, dict(id="other")), (session, dict(location=dict(directory="/other"))),
            (user, dict(text="other")), (raw[0], dict(id="another")),
            (user, dict(metadata=dict(paseoClientMessageId="probe"))), (user, dict(metadata={})),
            (timeline[0], dict(outcome="failed")), (answer["content"][0], dict(text="other")),
            (actions, dict(agent="other")), (actions, dict(model=dict(model, variant="changed"))),
            (session, dict(model=dict(model, variant="changed"))),
            (raw[0]["state"], dict(input=dict(path="/other"))),
            (raw[1]["state"], dict(status="error")), (raw[1]["state"]["input"], dict(content="other")),
            (raw[-1]["state"], dict(content=[])),
            (raw[-1]["state"]["content"][0], dict(text="changed\n")),
            (raw[-1]["state"]["content"][0], dict(type="attachment")),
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

    def snapshot(place, *args, created=None, **kwargs):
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
    check["command"] = check["command"].replace("-B -E -S -", "-B -E -")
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

    def snapshot(place, *args, created=None, **kwargs):
        if created and module.stat().st_nlink != 1:
            raise ValueError("Created file changed.")
        return original(place, created=created)

    def check(*args, reserve, created):
        assert created.observation["through"] == args[3]["seq"]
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


@pytest.mark.parametrize("witness,change", [
    ("committed", "none"), ("event", "none"),
    ("committed", "receipt"), ("committed", "capability"), ("committed", "command"),
    ("event", "trace"), ("event", "input"), ("event", "turn"), ("event", "footer"),
    ("committed", "final_capability"), ("committed", "final_receipt"),
    ("event", "final_trace"), ("event", "final_seat"),
])
def test_created_resume_binds_both_sdk_reads(witness, change):
    """Two reads agreeing with each other cannot replace a witnessed checkpoint."""
    client = native.NativeReply()
    try:
        client.setUp()
        state, labels, place = client.state(), client.a["seat"]["labels"], client.owner.placement
        attempt = state["attempts"][-1]
        client.inputs[2]["text"] = FIELDS["brief"] + "\n\nReturn evidence."
        attempt.update(accepted_id="task", prompt_hash=d._sha(client.inputs[2]["text"]))
        state["recovery"]["initial"] = d._sha("")
        tools = calls(client.owner.cwd)
        title = watch.delivery.TITLE
        if witness == "committed":
            client.committed(body=MARKER, tools=tools)
        else:
            client.write(*tools, native.answer(MARKER))
        rows = client.a["rows"]
        terminal = None
        if witness == "event":
            terminal = d.reply.wait(state, attempt, labels, rows, 3)
            assert terminal
        with patch.object(d.continuation, "snapshot", return_value=("anchor", "partial")):
            creation = d.continuation.created_checkpoint(state, FIELDS, place, rows)
        proof = d.reply.proof(state, attempt, place, title, labels, rows,
                              terminal=terminal, creation=creation)
        created, record = resume_intent(state, labels, rows, proof, creation)
        resume = record["resume"]
        path = client.cli / "page.json"
        original = path.read_text()

        def alter(kind):
            doc = json.loads(original)
            entries = doc["page"]["entries"]
            if kind == "receipt":
                del entries[-1]["turnCompletionSha256"]
            elif kind == "capability":
                doc["supported"] = False
            elif kind == "command":
                entries[-2]["item"]["detail"]["command"] = "other"
            elif kind == "trace":
                entries[-2]["item"]["metadata"]["exit"] = 1
            elif kind == "input":
                entries[2]["item"]["text"] = "other"
            elif kind == "turn":
                for entry in entries[2:]:
                    entry["turnId"] = "substituted"
            elif kind == "footer":
                entries[-1]["turnMetrics"][0]["value"] = "other"
            elif kind == "seat":
                doc["page"]["agent"]["runtimeInfo"]["sessionId"] = "other"
            else:
                assert kind == "none"
            path.write_text(json.dumps(doc))

        reserved = client.cli / "reserved"

        def reserve():
            reserved.touch(exist_ok=False)
            if change.startswith("final_"):
                alter(change.removeprefix("final_"))

        def issue():
            return d.continuation.native_resume(
                attempt, place, title, record, reserve=reserve, created=created
            )

        requests = client.cli / "requests"
        if change == "none":
            issue()
            request, = requests.read_text().splitlines()
            assert json.loads(request)["reserved"]
            assert json.loads(request)["options"]["messageId"] == resume["id"]
        elif change.startswith("final_"):
            assert issue() == {"withheld": True}
            assert reserved.exists() and not requests.exists()
        else:
            alter(change)
            with pytest.raises(ValueError, match="Native continuation unavailable"):
                issue()
            assert not reserved.exists() and not requests.exists()
    finally:
        client.doCleanups()

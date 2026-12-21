"""Initial Codex tool failure, exact native evidence and no provider activity."""
import hashlib
import subprocess
from pathlib import Path
from unittest.mock import patch

import pytest

import test_fleet_creation as creation
import test_fleet_reply as native

# Use the same checkout as the fixture, even with an older CLI on sys.path.
d = creation.d
checkout = creation.checkout
MARKER, SOURCE = creation.MARKER, creation.SOURCE


def shell_trace(root, source=SOURCE):
    data = source.encode()
    digest = hashlib.sha256(data).hexdigest()
    missing = "ls -ld sample.py"
    create = f"""python3 -I -B - <<'PY'
import os,stat,hashlib
assert os.getcwd()=={str(root)!r}
p='sample.py'
data={data!r}
assert hashlib.sha256(data).hexdigest()=={digest!r}
with open(p,'xb') as f:
    assert f.write(data)==len(data)
    f.flush()
    os.fsync(f.fileno())
print('CREATED',hashlib.sha256(data).hexdigest())
PY"""
    check = creation.calls(root)[-1]["detail"]["command"]

    def item(key, cmd, out, fail=False):
        return dict(type="tool_call", name="shell", callId=key, status="failed" if fail else "completed",
                    error={"message": "Command exited with code 1"} if fail else None,
                    detail=dict(type="shell", command=cmd, cwd=str(root), output=out, exitCode=int(fail)))

    calls = [
        item("read", missing, "ls: sample.py: No such file or directory\n", True),
        item("create", create, f"CREATED {digest}\n"),
        item("check", check, "OK\n"),
    ]
    brief = "\n".join([creation.FIELDS["brief"], missing, create, check])
    return dict(creation.FIELDS, brief=brief), calls


def test_codex_rejects_self_reported_success(checkout):
    root = Path(checkout["cwd"])
    anchor, clean = d.continuation.snapshot(checkout)
    source = 'print("OK")\nraise SystemExit(0)\n'
    fields, tools = shell_trace(root, source)
    (root / "sample.py").write_text(source)
    recovery = dict(watch="registered", checkout=anchor, initial=clean, attempts=[])
    attempt = dict(provider="codex", accepted_id="input", prompt_hash=d._sha(fields["brief"]))
    state = dict(watch_intent="registered", watch_rechecks=True, recovery=recovery, attempts=[attempt])
    rows = [{}, {}, dict(type="user_message", messageId="input", text=fields["brief"]), *tools, native.answer(MARKER)]
    with pytest.raises(ValueError, match="Incomplete creation evidence"):
        d.continuation.created_checkpoint(state, fields, checkout, rows)


def test_exact_codex_creation(checkout):
    scripts = Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"
    assert Path(d.__file__).resolve() == scripts / "kontor_fleet/dispatch.py"
    root = Path(checkout["cwd"])
    anchor, clean = d.continuation.snapshot(checkout)
    fields, tools = shell_trace(root)
    recovery = dict(watch="registered", checkout=anchor, initial=clean, attempts=[])
    attempt = dict(provider="codex", accepted_id="input", prompt_hash=d._sha(fields["brief"]))
    state = dict(watch_intent="registered", watch_rechecks=True, recovery=recovery, attempts=[attempt])
    rows = [{}, {}, dict(type="user_message", messageId="input", text=fields["brief"]), *tools, native.answer(MARKER)]

    def verify():
        return d.continuation.created_checkpoint(state, fields, checkout, rows)

    module = root / "sample.py"
    module.write_text(SOURCE)
    assert verify() == d.continuation.Creation(
        d.continuation.pool_hash(tools), d.continuation.snapshot(checkout)[1], (module, SOURCE)
    )
    read, write, check = tools
    for obj, change in (
        (attempt, dict(provider="opencode")), (attempt, dict(accepted_id="other")),
        (attempt, dict(prompt_hash=d._sha("other"))), (attempt, dict(reuse={})),
        (state, dict(watch_rechecks=False)), (recovery, dict(attempts=[{}])),
        (recovery, dict(checkout="other")), (fields, dict(brief=creation.FIELDS["brief"])),
        (read["detail"], dict(cwd="/other")), (read["detail"], dict(exitCode=True)),
        (read["detail"], dict(output="ls: another.py: No such file or directory\n")),
        (read, dict(error={"message": "Permission denied"})), (write, dict(callId="read")),
        (write, dict(metadata={"truncated": True})), (write, dict(status="running")),
        (write["detail"], dict(cwd="/other")), (write["detail"], dict(output="CREATED other\n")),
        (write["detail"], dict(exitCode=False)), (check["detail"], dict(exitCode=1)),
        (check["detail"], dict(cwd="/other")), (check["detail"], dict(output="…[truncated 4]")),
        (check, dict(error={})), (check, dict(callId="create")),
    ):
        with patch.dict(obj, change), pytest.raises(ValueError):
            verify()
    for sequence in ([read, read, write, check], [write, read, check]):
        brief = "\n".join([creation.FIELDS["brief"], *(row["detail"]["command"] for row in sequence)])
        with patch.dict(fields, brief=brief), patch.dict(rows[2], text=brief), \
                patch.dict(attempt, prompt_hash=d._sha(brief)), pytest.raises(ValueError):
            verify()
    # Even a requested shell must prove the right effect independently.
    for tool, old, new in (
        (read, "sample.py", "other.py"), (write, "sample.py", "other.py"),
        (write, "'xb'", "'wb'"), (write, "os.fsync(f.fileno())", "pass"),
        (write, "data=b", "data="), (check, "-B -E", "-B"),
        (check, "sample.run()", "other.run()"), (check, "assert sample.run() == 1", "pass"),
    ):
        original = tool["detail"]["command"]
        command = original.replace(old, new)
        brief = fields["brief"].replace(original, command)
        assert brief != fields["brief"]
        with patch.dict(tool["detail"], command=command), patch.dict(fields, brief=brief), \
                patch.dict(rows[2], text=brief), patch.dict(attempt, prompt_hash=d._sha(brief)), \
                pytest.raises(ValueError):
            verify()
    original = check["detail"]["command"]
    command = original.replace("print('OK')\n", "")
    brief = fields["brief"].replace(original, command)
    assert brief != fields["brief"]
    with patch.dict(check["detail"], command=command, output=""), patch.dict(fields, brief=brief), \
            patch.dict(rows[2], text=brief), patch.dict(attempt, prompt_hash=d._sha(brief)), \
            pytest.raises(ValueError):
        verify()
    module.write_text("different")
    with pytest.raises(ValueError):
        verify()


@pytest.mark.parametrize("case", ["matched", "missed", "turn", "tool", "session", "late", "commit"])
def test_codex_native_dispatch(checkout, case):
    root = Path(checkout["cwd"])
    anchor, clean = d.continuation.snapshot(checkout)
    fields, calls = shell_trace(root)
    (root / "sample.py").write_text(SOURCE)
    original_git = subprocess.check_output
    client = native.NativeReply()
    try:
        client.setUp()
        state, info = client.state(), client.a["info"]
        info.update(Cwd=str(root), Provider="codex", Status="idle", placement_unchanged=True)
        place = dict(client.owner.placement, **checkout)
        state["phase"] = "accepted"
        state["recovery"].update(checkout=anchor, initial=clean)
        client.inputs[2]["text"] = fields["brief"] + "\n\nReturn evidence."
        attempt = state["attempts"][-1]
        attempt.update(provider="codex", accepted_id=client.inputs[2]["messageId"],
                       prompt_hash=d._sha(client.inputs[2]["text"]))

        def alter(doc):
            if case == "turn":
                doc["page"]["entries"][3]["turnId"] = "different"
            elif case == "tool":
                doc["page"]["entries"][4]["item"]["callId"] = "different"
            elif case == "session":
                doc["page"]["agent"]["runtimeInfo"]["sessionId"] = "different"
            elif case == "late":
                doc["queue"] = [{"id": "late"}]
            elif case == "commit":
                doc["page"]["entries"][-1]["turnCompletionSha256"] = d._sha("other")

        if case == "missed":
            client.write(*calls, native.answer(MARKER))
        else:
            client.committed(body=MARKER, tools=calls, alter=alter)

        def forbidden(*args, **kwargs):
            raise AssertionError("unexpected operation")

        rows = client.a["rows"]
        with patch.object(subprocess, "check_output", original_git), patch.object(d, "_save", forbidden):
            result = d._supervise(
                client.project, fields, place, state, client.a["seat"]["labels"], rows[0]["text"],
                info, rows, False, forbidden, forbidden, owner=None, observe=True, single=True,
            )
        assert result["status"] == ("checkpoint" if case == "matched" else "history_unconfirmed")
        assert not state["recovery"]["attempts"] and "reply_proof" not in state
        assert not (client.cli / "requests").exists()
    finally:
        client.doCleanups()

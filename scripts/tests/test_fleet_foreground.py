"""Local foreground ownership with real leases, a private ledger and a simulated native seat."""

import hashlib
import json
import multiprocessing
import os
import signal
import socket
import time
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from functools import partial
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import pytest

import test_fleet_dispatch as delivery
import test_fleet_project as projects
from kontor_fleet import __main__ as cli
from kontor_fleet import dispatch, foreground, guidance, supervision, watcher


@pytest.fixture
def local(monkeypatch, request):
    client = delivery.Supervised()
    client.setUp()
    try:
        monkeypatch.delenv("PASEO_HOST", raising=False)
        client.reject = False
        config = projects.configure(client.root / "config", "TEST")
        (config / "orchestration/tooling.yml").write_bytes(
            (client.root / "orchestration/tooling.yml").read_bytes().replace(
                b"team/example/make: DEV", b"team/example/make: DEV, review: QA"
            )
        )
        if hasattr(request, "param"):
            client.project_name = request.param
            with (config / "orchestration/tooling.yml").open("a") as f:
                f.write(f"  paseo_project: {{id: p, name: {request.param}}}\n")
        client.project = projects.Project(config)
        client.root = client.project.bind()
        client.lease = client.project.identity, delivery.GOAL
        client.args = (
            client.root,
            client.host,
            delivery.BINDING,
            client.assignment,
            client.place,
            (),
            ("excluded",),
        )

        def resolve(*args, **kwargs):
            route = client.resolve(*args, **kwargs)
            route["policy_hash"] = hashlib.sha256(
                projects._fleet(args[0]).read_bytes()
            ).hexdigest()
            now = datetime.now(timezone.utc)
            end = now + timedelta(seconds=dispatch.direct.MAX_AGE)
            route["receipt"]["body"]["selected_validity"] = {
                "observed_at": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
                "valid_until": end.strftime("%Y-%m-%dT%H:%M:%SZ"),
            }
            return route

        with patch.object(dispatch.direct, "resolve_direct", resolve):
            yield client
    finally:
        client.doCleanups()


@contextmanager
def owner(client):
    with supervision.lease(*client.lease) as fd:
        assert fd is not None
        inputs = foreground._inputs(client.project, client.args)
        yield fd, client.project, client.args, client.lease, inputs, os.urandom(32)


def initial(*request, **kwargs):
    parent = SimpleNamespace(pid=os.getppid(), is_alive=lambda: True)
    return foreground._deliver(*request, parent=parent, **kwargs)


def interrupt(client, request):
    # Use the same accepted task, partial edit and error timeline as the ordinary supervisor.
    with patch.object(client, "deliver", lambda **_: initial(*request)):
        client.start()


@pytest.mark.parametrize("label", ["Unlabelled review", "QA • TEST-9 • Separate review"])
def test_record_admission_after_concurrent_review(local, label):
    delivery.Dispatch.real_pins(local)
    original = dispatch._send

    def after(*args, **kwargs):
        result = original(*args, **kwargs)
        path = local.cwd / "reader.json"
        path.write_text(json.dumps(dict(goal_id="review", role="QA", operation="verification",
                                        risk="routine", brief=label)))
        body = dict(profile=delivery.DIGEST, level="guided", prompt=label, prompt_hash=dispatch._sha(label))
        route = dict(policy_hash=delivery.DIGEST, model="qa", provider="reviewer", binding_key="review", effort="high")
        with patch.object(guidance, "_evaluate", return_value=body):
            pin = delivery.REAL_PREPARE(local.root, route, path)
        # Exercise an old writer of the ledger as well as the current one.
        if label.startswith("Unlabelled"):
            with guidance._history(local.lease[0]) as db:
                db.execute("DELETE FROM pin_work WHERE assignment_id=?", (pin["assignment_id"],))
        return result

    with owner(local) as request, patch.object(dispatch, "_send", side_effect=after):
        initial(*request)
        state = dispatch._read_state(*local.lease, observe=True)
        assert local.sends == [delivery.PROMPT]
        assert state["phase"] == "accepted"
        assert state["attempts"][-1]["accepted_id"]


def settle_assignment(local):
    with guidance._history(local.lease[0], wait=False) as db:
        db.execute(
            "INSERT INTO pins VALUES ('pin', 'test', ?, '', 0, '', '', '')", (local.lease[1],)
        )
        db.execute("INSERT INTO results VALUES (1,'pin','intervention','a','b','c')")


@pytest.mark.parametrize("resumed", [False, True], ids=["original", "resume"])
@pytest.mark.parametrize("event", ["completed", "lost", "stop", "settled", "new_unknown"])
def test_guarded_turn_keeps_one_listener_through_owner_checks(local, resumed, event):
    # The SDK transport is simulated. Keep the real wait, lease and reservation checks.
    wait = dispatch.reply.wait
    witness = {"event": delivery.DIGEST}

    def listen(attempt, operation, recheck):
        assert operation["input"] == (local.reserved_id if resumed else "task")
        if event == "new_unknown":
            # New history holds another order, never observation of an existing effect.
            with guidance._history(local.lease[0]) as db:
                db.execute("INSERT INTO pins VALUES ('earlier','old','another','',0,'x','guided','y')")
        assert recheck() == "running"
        if event == "lost":
            return None
        agent = local.agents[-1]
        agent["rows"].append(dict(type="assistant_message", text="Done.", messageId="reply"))
        agent["info"]["Status"] = agent["seat"]["status"] = "idle"
        assert recheck() == "idle"
        return witness

    def prove(*args, terminal, guarded_final, issuing_final, parent_final):
        assert guarded_final and not issuing_final and not parent_final
        assert terminal == witness
        if event == "stop":
            (local.project.state / "STOP").touch()
        if event == "settled":
            settle_assignment(local)
        return dict(result_sha256=dispatch._sha("Done."), terminal_event_sha256=terminal["event"])

    with owner(local) as request:
        if resumed:
            interrupt(local, request)
        module, name = (
            (dispatch.continuation, "native_resume") if resumed else (dispatch, "_send")
        )
        issue = getattr(module, name)

        def begin(*args, **kwargs):
            result = issue(*args, **kwargs)
            if resumed and not kwargs.get("reserve"):
                if local.agents[-1]["info"]["Status"] == "running":
                    raise ValueError("Native resume proof requires an idle turn.")
                return result  # Read back the same native admission.
            agent = local.agents[-1]
            if resumed:
                # Defer the fixture's immediate answer until the assignment check.
                assert agent["rows"].pop()["messageId"] == "reply"
            agent["info"]["Status"] = agent["seat"]["status"] = "running"
            return result

        enrollment = dict(session=delivery.DIGEST, seq=2, attempts=[], checkout="checkout")
        with (
            patch.object(module, name, begin),
            patch.object(dispatch.continuation, "enroll", return_value=enrollment),
            patch.object(dispatch.reply, "wait", wait),
            patch.object(dispatch.reply, "proof", side_effect=prove) as proof,
            patch.object(dispatch.continuation, "foreground", side_effect=listen) as listener,
            patch.object(dispatch.continuation, "_native", side_effect=AssertionError("detached")),
            patch.object(dispatch, "_wait_turn", side_effect=AssertionError("blind wait")),
        ):
            run = foreground._deliver if resumed else initial
            if event in ("stop", "settled"):
                with pytest.raises(ValueError, match="stopped|settled"):
                    run(*request)
            else:
                result = run(*request)
                expected = "history_unconfirmed" if event == "lost" else "reply_observed"
                assert result["status"] == expected
            listener.assert_called_once()
            assert proof.call_count == int(event != "lost")
    assert local.sends == [delivery.PROMPT] and len(getattr(local, "sent", [])) == int(resumed)
    assert not watcher.pending(local.project.identity)


@pytest.mark.parametrize("change", ["stop", "settled", "inputs"])
def test_recheck_guarded_reservation_after_native_resume_proof(local, change):
    with owner(local) as request:
        interrupt(local, request)
        issue = dispatch.continuation.native_resume
        pending = []

        def admit(*args, **kwargs):
            proof = issue(*args, **kwargs)
            if not kwargs.get("reserve"):
                pending.append(dispatch._read_state(*local.lease))
                if change == "stop":
                    (local.project.state / "STOP").touch()
                elif change == "settled":
                    settle_assignment(local)
                else:
                    local.assignment.write_bytes(local.assignment.read_bytes() + b"\n")
            return proof

        with (
            patch.object(dispatch.continuation, "native_resume", admit),
            pytest.raises(ValueError, match="stopped|settled|inputs changed"),
        ):
            foreground._deliver(*request)
        before, = pending
        assert before["phase"] == "resuming" and dispatch._read_state(*local.lease) == before
        assert len(local.sent) == 1


def test_only_original_key_may_reconcile_and_observer_cannot_write(local):
    with owner(local) as request:
        interrupt(local, request)
        before = dispatch._read_state(*local.lease)
        digest = hashlib.sha256(request[-1]).hexdigest()
        assert before["initiator"] == digest
        assert request[-1].hex() not in json.dumps(before)
        assert not watcher.pending(local.project.identity)
        assert local.deliver(observe=True)["status"] == "interrupted"
        assert dispatch._read_state(*local.lease) == before
        with pytest.raises(ValueError, match="already has a supervisor"):
            foreground.run(local.project, *local.args)
        for wrong in (os.urandom(32), bytes.fromhex(digest)):
            with pytest.raises(ValueError):
                foreground._deliver(*request[:-1], wrong)
        with pytest.raises(ValueError):
            initial(*request)
        assert not local.sent
    # Losing the process lock does not give a new CLI invocation the original key.
    for supervise in (False, True):
        with pytest.raises(ValueError, match="initiating caller"):
            local.deliver(supervise=supervise)
    assert dispatch._read_state(*local.lease) == before
    assert local.sends == [delivery.PROMPT] and not local.sent


def test_initiator_digest_and_deadline_cannot_be_dropped_from_the_recorded_scope(local):
    with owner(local) as request:
        interrupt(local, request)
    before = dispatch._read_state(*local.lease)
    legacy = {k: v for k, v in before.items() if k != "initiator"}
    with patch.object(dispatch, "_paseo") as native:
        with (
            patch.object(dispatch, "_read_state", return_value=legacy),
            pytest.raises(ValueError, match="original assignment"),
        ):
            local.deliver(supervise=True)
        local.place.write_text(local.place.read_text().replace("2099", "2098"))
        with pytest.raises(ValueError, match="original assignment"):
            local.deliver(observe=True)
        native.assert_not_called()
    assert dispatch._read_state(*local.lease) == before


def test_historical_dispatch_keeps_its_original_non_delegated_retry(local):
    local.start()
    before = dispatch._read_state(*local.lease)
    assert "initiator" not in before
    with owner(local) as request:
        for guarded in (initial, foreground._deliver):
            with pytest.raises(ValueError):
                guarded(*request)
    assert dispatch._read_state(*local.lease) == before
    assert local.deliver(supervise=True)["status"] == "reply_observed"
    assert local.sends == [delivery.PROMPT] and len(local.sent) == 1


def test_standalone_cli_guards_new_local_dispatch_only_once(local):
    args = cli._commands().parse_args(
        [
            "--config-dir",
            str(local.project.config),
            "dispatch",
            "--binding-key",
            delivery.BINDING,
            "--assignment",
            str(local.assignment),
            "--placement",
            str(local.place),
            "--host-file",
            str(local.host),
            "--excluded-vendor",
            "excluded",
            "--guard-dispatch",
        ]
    )
    with (
        patch.object(foreground, "_protect", initial),
        patch.object(dispatch.continuation, "enroll", return_value=None),
    ):
        result = cli.run(args)
        assert result["status"] == "accepted" and result["snapshot"] == local.root.name
        with pytest.raises(ValueError, match="new assignment"):
            cli.run(args)
    assert len(local.agents) == 1 and local.sends == [delivery.PROMPT]


def test_standalone_cli_guarded_side_work_keeps_the_callers_key(local):
    args = cli._commands().parse_args(
        [
            "--config-dir",
            str(local.project.config),
            "dispatch",
            "--binding-key",
            delivery.BINDING,
            "--assignment",
            str(local.assignment),
            "--placement",
            str(local.place),
            "--host-file",
            str(local.host),
            "--excluded-vendor",
            "excluded",
            "--guard-dispatch",
            "--side-work",
        ]
    )
    calls = []

    def guarded(*request, **kwargs):
        calls.append(kwargs)
        return initial(*request, **kwargs)

    with (
        patch.object(foreground, "_protect", guarded),
        patch.object(dispatch.continuation, "enroll", return_value=None),
    ):
        result = cli.run(args)
    assert result["status"] == "accepted" and result["snapshot"] == local.root.name
    assert calls == [{"side_work": True}]
    assert local.session_keys == []
    assert local.sends == [delivery.PROMPT]


def forwarding_worker(channel, *args, marker, **options):
    """Real spawned worker: the real delivery reaches _dispatch with side_work."""
    seen = {}

    def record(*_args, **kwargs):
        seen.update(kwargs)
        return {"status": "accepted"}

    with patch.object(dispatch, "_dispatch", record):
        foreground._worker(channel, *args, **options)
    Path(marker).write_text(json.dumps({
        "options": sorted(options),
        "side_work": seen.get("side_work", False),
        "side_work_kwarg": "side_work" in seen,
    }))


def crashing_worker(channel, *args, marker, side_work=False):
    with channel:
        socket.recv_fds(channel, 1, 1)
        Path(marker).write_text(json.dumps({"side_work": side_work}))
        os.kill(os.getpid(), signal.SIGKILL)


@pytest.mark.parametrize("flag, expected", [(["--side-work"], True), ([], False)])
def test_guard_dispatch_spawns_side_work_to_delivery(local, flag, expected):
    marker = local.cwd / "child.json"
    args = cli._commands().parse_args(
        [
            "--config-dir",
            str(local.project.config),
            "dispatch",
            "--binding-key",
            delivery.BINDING,
            "--assignment",
            str(local.assignment),
            "--placement",
            str(local.place),
            "--host-file",
            str(local.host),
            "--excluded-vendor",
            "excluded",
            "--guard-dispatch",
            *flag,
        ]
    )
    with (
        patch.object(foreground, "_worker", partial(forwarding_worker, marker=str(marker))),
        patch.object(dispatch.continuation, "enroll", return_value=None),
    ):
        result = cli.run(args)
    assert result["status"] == "accepted" and result["snapshot"] == local.root.name
    seen = json.loads(marker.read_text())
    assert seen["options"] == (["side_work"] if expected else [])
    assert seen["side_work_kwarg"] is True
    assert seen["side_work"] is expected


@pytest.mark.parametrize("side_work", [True, False])
def test_crash_reconcile_keeps_side_work(local, side_work):
    marker = local.cwd / "crash.json"
    seen = {}

    def reconcile(*_args, **kwargs):
        seen.update(kwargs)
        return {"status": "reconciled"}

    with (
        owner(local) as request,
        patch.object(foreground, "_worker", partial(crashing_worker, marker=str(marker))),
        patch.object(foreground, "_deliver", reconcile),
    ):
        result = foreground._protect(
            *request, **({"side_work": True} if side_work else {})
        )
    assert result == {"status": "reconciled", "dispatcher_exit": -signal.SIGKILL}
    assert json.loads(marker.read_text())["side_work"] is side_work
    assert seen.get("side_work", False) is side_work
    assert ("side_work" in seen) is side_work


@pytest.mark.parametrize(
    "flag", [["--observe"], ["--pin", "old"], ["--label", "watch"]]
)
def test_guard_is_exclusive_to_new_standalone_work(local, flag):
    args = cli._commands().parse_args(
        [
            "--config-dir",
            str(local.project.config),
            "dispatch",
            "--binding-key",
            delivery.BINDING,
            "--assignment",
            str(local.assignment),
            "--placement",
            str(local.place),
            "--guard-dispatch",
            *flag,
        ]
    )
    with (
        patch.object(foreground, "run") as run,
        pytest.raises(ValueError, match="standalone"),
    ):
        cli.run(args)
    run.assert_not_called()


def test_foreground_inputs_accept_unchanged_legacy_goal_snapshot(local):
    config = local.project.config
    _, legacy, _ = projects._legacy_goal_pin(local.project, config)
    local.root = legacy
    local.args = (legacy, *local.args[1:])
    with owner(local) as request:
        assert local.project.selected() == legacy
        assert request[-2]["profile"]["source"] == "local"
        nested = config / "orchestration/extra/goals.yml"
        nested.chmod(0o600)
        nested.write_text("schema_version: 2\n")
        with pytest.raises(ValueError, match="Local selection changed"):
            foreground._inputs(local.project, local.args)
        nested.write_text("schema_version: 1\n")
        nested.chmod(0o400)
        assert foreground._inputs(local.project, local.args)["profile"]["source"] == "local"


@pytest.mark.parametrize("name", ["PASEO_AGENT_ID", "PASEO_HOST"])
def test_remote_or_child_context_cannot_start_worker(local, monkeypatch, name):
    monkeypatch.setenv(name, "foreign")
    with patch.object(foreground, "_protect") as start, pytest.raises(ValueError):
        foreground.run(local.project, *local.args)
    start.assert_not_called()


@pytest.mark.parametrize(
    "change",
    ["assignment", "placement", "expired", "host", "fleet", "STOP", "ledger", "lease"],
)
def test_original_inputs_are_rechecked_before_recovery(local, change):
    with owner(local) as request:
        interrupt(local, request)
        if change == "assignment":
            local.assignment.write_bytes(local.assignment.read_bytes() + b"\n")
        elif change in ("placement", "expired"):
            year = "2000" if change == "expired" else "2098"
            local.place.write_text(local.place.read_text().replace("2099", year))
        elif change == "host":
            local.host.write_text("different")
        elif change == "fleet":
            policy = projects._fleet(local.project.config)
            policy.write_bytes(policy.read_bytes() + b"# updated\n")
        elif change == "STOP":
            (local.project.state / "STOP").touch()
        else:
            path = request[-2]["ledger"]
            if change == "lease":
                path = path.parent / (guidance._hash(list(local.lease)) + ".lock")
            # A byte-identical replacement no longer names the held resource.
            original = path.rename(path.with_suffix(".old"))
            path.touch(mode=0o600)
            path.write_bytes(original.read_bytes())
        with pytest.raises(ValueError), patch.object(dispatch, "_paseo") as native:
            foreground._deliver(*request)
        native.assert_not_called()
    assert local.sends == [delivery.PROMPT] and not local.sent


def test_dead_parent_cannot_start_a_guarded_seat(local):
    with owner(local) as request, pytest.raises(ValueError, match="caller exited"):
        foreground._deliver(
            *request, parent=SimpleNamespace(pid=os.getppid(), is_alive=lambda: False)
        )
    assert local.agents == []


@pytest.mark.parametrize("phase", ["placing", "sending", "issued"])
def test_crash_before_or_around_first_send_never_authorizes_a_new_send(local, phase):
    def crash(*args, **kwargs):
        real(*args, **kwargs)
        if phase == "issued" or args[3] == phase:
            raise SystemExit

    name = "_send" if phase == "issued" else "_save"
    real = getattr(dispatch, name)
    with (
        owner(local) as request,
        patch.object(dispatch.continuation, "enroll", return_value=None),
    ):
        with patch.object(dispatch, name, crash), pytest.raises(SystemExit):
            initial(*request)
        if phase == "placing":
            with pytest.raises(ValueError, match="No original work input"):
                foreground._deliver(*request)
            assert not local.agents
        else:
            expected = "accepted" if phase == "issued" else "uncertain"
            assert foreground._deliver(*request)["status"] == expected
            assert len(local.agents) == 1
    assert local.sends == ([delivery.PROMPT] if phase == "issued" else [])


@pytest.mark.parametrize("phase", ["placing", "sending", "checking", "resuming"])
def test_stop_after_reservation_precedes_each_effect(local, phase):
    save = dispatch._save
    continuing = phase in ("checking", "resuming")

    def stop(*args, **kwargs):
        save(*args, **kwargs)
        if args[3] == phase:
            (local.project.state / "STOP").touch()

    with owner(local) as request:
        if continuing:
            interrupt(local, request)
        with (
            patch.object(dispatch, "_save", stop),
            patch.object(dispatch.continuation, "enroll", return_value=None),
            pytest.raises(ValueError, match="stopped"),
        ):
            (foreground._deliver if continuing else initial)(*request)
    assert len(local.agents) == int(phase != "placing")
    assert local.sends == ([delivery.PROMPT] if continuing else [])
    assert not getattr(local, "sent", [])


@pytest.mark.parametrize("phase", ["placing", "sending", "resuming"])
def test_stop_during_last_ledger_read_withholds_transport(local, phase):
    check = dispatch._check_pending

    def cancel(db, goal, slot, state):
        if state["phase"] == phase:
            (local.project.state / "STOP").touch()
        check(db, goal, slot, state)

    continuing = phase == "resuming"
    with owner(local) as request:
        if continuing:
            interrupt(local, request)
        with (
            patch.object(dispatch, "_check_pending", cancel),
            patch.object(dispatch.continuation, "enroll", return_value=None),
            pytest.raises(ValueError, match="stopped"),
        ):
            (foreground._deliver if continuing else initial)(*request)
    assert len(local.agents) == int(phase != "placing")
    assert local.sends == ([delivery.PROMPT] if continuing else [])
    assert not getattr(local, "sent", [])
    if continuing:
        state = dispatch._read_state(*local.lease)
        assert state["phase"] == "accepted" and not state["recovery"]["attempts"]


@pytest.mark.parametrize("exited", [False, True])
def test_cancellation_while_creating_prompt_withholds_input(local, exited):
    parent = SimpleNamespace(pid=os.getppid(), is_alive=lambda: True)
    write = Path.write_text

    def cancel(file, *args, **kwargs):
        if file.name == "prompt":
            if exited:
                parent.is_alive = lambda: False
            else:
                (local.project.state / "STOP").touch()
        return write(file, *args, **kwargs)

    with (
        owner(local) as request,
        patch.object(dispatch.continuation, "enroll", return_value=None),
        patch.object(Path, "write_text", cancel),
        pytest.raises(ValueError, match="exited|stopped"),
    ):
        foreground._deliver(*request, parent=parent)
    assert not local.sends and len(local.agents) == 1
    assert dispatch._read_state(*local.lease)["phase"] == "placing"


@pytest.mark.parametrize("phase", ["placing", "sending"])
def test_concurrent_result_during_input_validation_blocks_release(local, phase):
    pending = False
    check = dispatch._check_pending
    inputs = foreground._inputs

    def checked(db, goal, slot, state):
        nonlocal pending
        check(db, goal, slot, state)
        pending = state["phase"] == phase

    def settle(*args):
        if pending:
            settle_assignment(local)
        return inputs(*args)

    with (
        owner(local) as request,
        patch.object(dispatch.continuation, "enroll", return_value=None),
        patch.object(dispatch, "_check_pending", checked),
        patch.object(foreground, "_inputs", settle),
        pytest.raises(ValueError, match="settled|already has a result"),
    ):
        initial(*request)
    assert pending and not local.sends and len(local.agents) == int(phase == "sending")


def test_prompt_preparation_precedes_native_readiness_check(local):
    write = Path.write_text

    def permission(file, *args, **kwargs):
        if file.name == "prompt":
            local.agents[-1]["info"]["PendingPermissions"] = [{"id": "permission"}]
        return write(file, *args, **kwargs)

    with (
        owner(local) as request,
        patch.object(dispatch.continuation, "enroll", return_value=None),
        patch.object(Path, "write_text", permission),
        pytest.raises(ValueError),
    ):
        initial(*request)
    assert len(local.agents) == 1 and not local.sends


def test_initiator_exits_before_transferring_lease():
    control, remote = socket.socketpair()
    control.close()
    with patch.object(foreground, "_deliver") as deliver:
        foreground._worker(remote)
    deliver.assert_not_called()


def test_caller_cancels_before_worker_returns_receipt(local):
    control, remote = socket.socketpair()
    with owner(local) as request, control, remote:
        socket.send_fds(control, [b"+"], [request[0]])
        control.close()
        with (
            patch.object(multiprocessing, "parent_process", return_value=SimpleNamespace(
                pid=os.getppid(), is_alive=lambda: False,
            )),
            patch.object(dispatch, "_paseo") as native,
        ):
            foreground._worker(remote, *request[1:])
            native.assert_not_called()
        with supervision.owner(*local.lease) as acquired:
            assert not acquired


def simulated_worker(channel, *args, mode, marker):
    """Real spawned worker and descriptor transfer, substituting only the delivery body."""

    def act(fd, project, arguments, lease, inputs, key, *, parent):
        assert parent.pid == os.getppid() and parent.is_alive()
        lock = inputs["ledger"].parent / (guidance._hash(list(lease)) + ".lock")
        assert os.path.samestat(os.fstat(fd), lock.lstat())
        assert not os.get_inheritable(fd)
        with supervision.owner(*lease) as acquired:
            assert not acquired
        marker.write_text(str(os.getpid()))
        if mode.startswith("observe-"):
            def recheck():
                if mode == "observe-stall":
                    os.kill(os.getpid(), signal.SIGSTOP)
                if mode == "observe-cancel":
                    raise ValueError("Stopped during inspection.")
                if mode == "observe-crash":
                    os.kill(os.getpid(), signal.SIGKILL)
                if mode == "observe-veto":
                    return "stop"
                return "idle"

            state = dispatch._read_state(*lease, observe=True)
            attempt = state["attempts"][-1]
            request = dict(
                operation=lease[1], attempt=attempt["nonce"],
            )
            event = dispatch.continuation.foreground(
                attempt, dict(labels=request, deadline=int((time.time() + 30) * 1000)), recheck
            )
            if mode == "observe-veto":
                os.kill(os.getpid(), signal.SIGKILL)
            return dict(status="observed", event=event)
        if mode == "held":
            raise ValueError("ordinary refusal")
        if mode == "lost":
            os._exit(0)
        if mode == "partial":
            channel.sendall(b"{")
        if mode in ("crash", "partial", "cancel"):
            os.kill(os.getpid(), signal.SIGTERM if mode == "cancel" else signal.SIGKILL)
        return {"status": "accepted"}

    with patch.object(foreground, "_deliver", act):
        foreground._worker(channel, *args)


@pytest.mark.parametrize(
    "mode", ["accepted", "held", "lost", "cancel", "partial", "crash"]
)
def test_spawned_worker_and_original_owner_reconcile_only_a_definitive_crash(
    local, mode
):
    marker = local.cwd / "child"
    real = foreground._deliver

    def reconcile(*args):
        assert mode == "crash"
        child = int(marker.read_text())
        assert child != os.getpid() and all(
            p.pid != child for p in multiprocessing.active_children()
        )
        with supervision.owner(*local.lease) as acquired:
            assert not acquired
        return real(*args)

    with owner(local) as request:
        interrupt(local, request)
        worker = partial(simulated_worker, mode=mode, marker=marker)
        with (
            patch.object(foreground, "_worker", worker),
            patch.object(foreground, "_deliver", side_effect=reconcile) as retry,
        ):
            if mode in ("cancel", "lost", "partial"):
                with pytest.raises(ValueError, match="recoverable crash"):
                    foreground._protect(*request)
            else:
                result = foreground._protect(*request)
                if mode == "crash":
                    assert result["dispatcher_exit"] == -signal.SIGKILL
                    assert (
                        result["status"] == "reply_observed"
                        and result["worktree_changed"]
                    )
                    assert result["message_id"] == "task"
                    assert real(*request)["reply_hash"] == dispatch._sha("Done.")
                else:
                    assert result["status"] == mode
            assert marker.is_file() and retry.call_count == int(mode == "crash")
    assert len(local.agents) == 1 and local.sends == [delivery.PROMPT]
    assert len(local.sent) == int(mode == "crash")
    with supervision.owner(*local.lease) as acquired:
        assert acquired


@pytest.mark.parametrize("mode", ["live", "cancel", "crash", "stall", "veto"])
@pytest.mark.parametrize("local", ["Local engineering"], indirect=True)
def test_caller_keeps_native_listener_across_dispatcher_exit(local, mode):
    marker = local.cwd / "child"
    witness = dict(event=delivery.DIGEST)
    native = dispatch.continuation

    def listen(attempt, operation, recheck):
        assert operation["step"] == "terminal" and operation["input"] == "task"
        assert attempt["agent_id"] == local.a["info"]["Id"]
        token = native._inspection_until.set(time.monotonic() + (0.4 if mode == "stall" else 4))
        try:
            status = recheck()
            if mode == "crash":
                assert status == "running"
                with guidance._history(local.lease[0]) as db:
                    db.execute("INSERT INTO pins VALUES ('earlier','old','another','',0,'x','guided','y')")
                local.a["info"]["Status"] = local.a["seat"]["status"] = "idle"
                local.a["rows"].append(dict(type="assistant_message", text="Done.", messageId="reply"))
                assert recheck() == "idle"
            else:
                assert status == ("stop" if mode in ("cancel", "veto") else "idle")
                if status == "stop":
                    return None
        finally:
            native._inspection_until.reset(token)
        return witness

    with owner(local) as request:
        interrupt(local, request)
        local.a["rows"].pop()
        local.a["info"]["Status"] = local.a["seat"]["status"] = "running"
        worker = partial(simulated_worker, mode="observe-" + mode, marker=marker)
        with (
            patch.object(foreground, "_worker", worker),
            patch.object(native, "foreground", side_effect=listen) as listener,
            patch.object(dispatch.reply, "proof", return_value=dict(result_sha256=delivery.DIGEST)) as proof,
        ):
            if mode == "stall":
                with pytest.raises(TimeoutError):
                    foreground._protect(*request)
            elif mode == "veto":
                with patch.object(foreground, "_deliver") as retry, pytest.raises(
                    ValueError, match="recoverable crash"
                ):
                    foreground._protect(*request)
                retry.assert_not_called()
            else:
                result = foreground._protect(*request)
                if mode == "crash":
                    assert result["dispatcher_exit"] == -signal.SIGKILL
                    assert result["status"] == "reply_observed"
                    assert proof.call_args.kwargs["terminal"] == witness
                elif mode == "cancel":
                    assert result["status"] == "held"
                else:
                    assert result == dict(status="observed", event=witness)
            listener.assert_called_once()
            assert proof.call_count == int(mode == "crash")
        assert not any(p.pid == int(marker.read_text()) for p in multiprocessing.active_children())
    assert local.sends == [delivery.PROMPT] and not local.sent


def acceptance_args(local, message, *extra):
    return cli._commands().parse_args(
        [
            "--config-dir",
            str(local.project.config),
            "dispatch",
            "--binding-key",
            delivery.BINDING,
            "--host-file",
            str(local.host),
            "--excluded-vendor",
            "excluded",
            "--assignment",
            str(local.assignment),
            "--placement",
            str(local.place),
            "--record-acceptance",
            message,
            *extra,
        ]
    )


@pytest.mark.parametrize(
    "extra", [["--observe"], ["--guard-dispatch"], ["--label", "job"]]
)
def test_acceptance_cannot_be_combined_with_another_mode(local, extra):
    with pytest.raises(ValueError, match="separate"):
        cli.run(acceptance_args(local, "input", *extra))
    assert not local.agents


def test_orphaned_guarded_acceptance_requires_a_unique_proven_reply_and_no_live_owner(
    local,
):
    with owner(local) as request:
        interrupt(local, request)
        local.drop = "before"
        assert foreground._deliver(*request)["status"] == "resume_unconfirmed"
        args = acceptance_args(local, local.reserved_id, "--pin", local.root.name)
        with pytest.raises(ValueError, match="already has a supervisor"):
            cli.run(args)
    before = dispatch._read_state(*local.lease)
    assert before["phase"] == "resuming"
    with pytest.raises(ValueError, match="matching"):
        cli.run(args)
    local.a["rows"].extend(
        [
            dict(type="user_message", text=local.sent[0], messageId=local.reserved_id),
            dict(type="assistant_message", text="done", messageId="reply"),
        ]
    )
    local.a["info"]["Status"] = local.a["seat"]["status"] = "idle"
    assert local.deliver(observe=True)["status"] == "reply_observed"
    with pytest.raises(ValueError, match="matching"):
        cli.run(acceptance_args(local, "different"))
    with (
        patch.object(
            dispatch.continuation, "native_resume", side_effect=ValueError("no turn")
        ),
        pytest.raises(ValueError, match="matching"),
    ):
        cli.run(args)
    assert dispatch._read_state(*local.lease) == before
    with guidance._history(local.lease[0]) as db:
        db.execute("INSERT INTO pins VALUES ('earlier','old','another','',0,'x','guided','y')")
    result = cli.run(args)
    assert result == dict(
        status="accepted", message_id=local.reserved_id, snapshot=local.root.name
    )
    after = dispatch._read_state(*local.lease)
    assert after["phase"] == "accepted" and after["revision"] == before["revision"] + 1
    assert after["initiator"] == before["initiator"]
    assert after["recovery"]["attempts"][-1]["accepted_id"] == local.reserved_id
    assert cli.run(args) == result
    with pytest.raises(ValueError, match="initiating caller"):
        local.deliver(supervise=True)
    assert dispatch._read_state(*local.lease) == after
    assert len(local.sent) == len(local.agents) == 1
    assert local.sends == [delivery.PROMPT]


@pytest.mark.parametrize("target", ["lease", "ledger"])
def test_guarded_acceptance_refuses_a_replaced_file_during_proof(local, target):
    with owner(local) as request:
        interrupt(local, request)
        local.drop = "before"
        assert foreground._deliver(*request)["status"] == "resume_unconfirmed"
    local.a["rows"].extend([
        dict(type="user_message", text=local.sent[0], messageId=local.reserved_id),
        dict(type="assistant_message", text="done", messageId="reply"),
    ])
    local.a["info"]["Status"] = local.a["seat"]["status"] = "idle"
    before = dispatch._read_state(*local.lease)
    read = dispatch.dispatch

    def replace(*args, **kwargs):
        receipt = read(*args, **kwargs)
        assert receipt["status"] == "reply_observed"
        path = guidance._state_file(local.lease[0], create=False)
        if target == "lease":
            path = path.parent / (guidance._hash(list(local.lease)) + ".lock")
        original = path.rename(path.with_suffix(".old"))
        path.write_bytes(original.read_bytes())
        path.chmod(0o600)
        return receipt

    with patch.object(dispatch, "dispatch", replace), pytest.raises(ValueError, match=target):
        cli.run(acceptance_args(local, local.reserved_id))
    assert dispatch._read_state(*local.lease) == before
    assert len(local.sent) == len(local.sends) == 1

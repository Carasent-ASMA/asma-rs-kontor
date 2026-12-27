"""One local Direct assignment under its original, live foreground caller."""

from __future__ import annotations

import hashlib
import json
import multiprocessing
import os
import signal
import socket
import sqlite3
import stat
import time
from contextlib import closing, suppress
from datetime import datetime
from pathlib import Path

from . import continuation, dispatch, guidance, supervision, watcher
from .dispatch import require
from .project import _digest, _read_local

_CRASHES = (-signal.SIGKILL, -signal.SIGSEGV, -signal.SIGBUS)


def _check_stop(project):
    try:
        (project.state / "STOP").lstat()
    except FileNotFoundError:
        return
    raise ValueError("Foreground dispatch stopped.")


def _inputs(project, arguments):
    pin, host, _, assignment, placement, _, _ = arguments
    profile = project._profile()
    require(
        profile["source"] == "local"
        and not os.environ.get("PASEO_AGENT_ID")
        and not os.environ.get("PASEO_HOST"),
        "Local foreground owner required.",
    )
    shared = Path(profile["shared_fleet"]) if "shared_fleet" in profile else None
    require(
        pin == project.selected() and _digest(_read_local(project.config, shared)) == pin.name,
        "Local selection changed.",
    )
    place, placement_hash = guidance._json(placement)
    assignment_hash = guidance._json(assignment)[1]
    host_hash = hashlib.sha256(dispatch.direct._sources(pin, host)[-1]).hexdigest()
    dispatch._deadline(place)
    _check_stop(project)
    return dict(
        profile=profile,
        assignment=assignment_hash,
        placement=placement_hash,
        host=host_hash,
        **_ledger(project),
    )


def _ledger(project):
    ledger = guidance._state_file(project.identity, create=False)
    info = ledger.lstat()
    require(stat.S_ISREG(info.st_mode), "Expected a regular assignment ledger.")
    return dict(ledger=ledger, device=info.st_dev, inode=info.st_ino)


def _check_lease(fd, lease, inputs):
    ledger = inputs["ledger"].lstat()
    require(
        (ledger.st_dev, ledger.st_ino) == (inputs["device"], inputs["inode"]),
        "Assignment ledger changed.",
    )
    held = os.fstat(fd)
    lock = inputs["ledger"].parent / (guidance._hash(list(lease)) + ".lock")
    require(
        stat.S_ISREG(held.st_mode)
        and held.st_nlink == 1
        and held.st_uid == os.getuid()
        and not held.st_mode & 0o077
        and os.path.samestat(held, lock.lstat()),
        "Assignment lease changed.",
    )


def _deliver(fd, project, arguments, lease, inputs, key, *, parent=None, observed=None, side_work=False):
    def check_owner():
        _check_lease(fd, lease, inputs)
        _check_stop(project)
        if parent is not None:
            require(
                parent.pid == os.getppid() and parent.is_alive(),
                "Initiating caller exited.",
            )

    def authorize(*, lease_only=False):
        if lease_only:
            return _check_lease(fd, lease, inputs)
        require(inputs == _inputs(project, arguments), "Original inputs changed.")
        check_owner()
        return check_owner

    authorize()
    route_held, latest_capacity = dispatch._fleet_observers()
    return dispatch._dispatch(
        *arguments,
        watcher.check_handoff,
        lease=lease,
        supervise=True,
        authorize=authorize,
        initiator=key,
        reconcile_only=parent is None,
        witnessed=observed,
        side_work=side_work,
        route_held=route_held,
        latest_capacity=latest_capacity,
    )


def _listen(channel, operation, recheck):
    """Only the caller subscribes. The dispatcher still checks the live assignment."""
    request = json.dumps([operation["labels"], operation["deadline"]]).encode()
    channel.sendall(b"?" + request + b"\n")
    with channel.makefile("rb") as stream:
        while True:
            line = stream.readline()
            if not line.startswith(b"?"):
                return json.loads(line)
            token = continuation._inspection_until.set(float(line[1:]))
            try:
                status = recheck()
            except Exception:
                channel.sendall(b"x")
                raise
            finally:
                continuation._inspection_until.reset(token)
            channel.sendall({"running": b"r", "idle": b"i", "stop": b"s", "interrupted": b"e"}[status])


def _observe_turn(child, channel, stream, request, fd, project, arguments, lease, inputs, key):
    # The worker supplies no command or script. Rebuild the read-only
    # operation from the caller's accepted reservation.
    labels, deadline = json.loads(request)
    _check_lease(fd, lease, inputs)
    _check_stop(project)
    state = dispatch._read_state(*lease, observe=True)
    attempt = state["attempts"][-1]
    steps = state["recovery"]["attempts"]
    active = steps[-1] if steps else attempt
    require(
        state["initiator"] == hashlib.sha256(key).hexdigest()
        and (state["phase"] == "accepted" or (
            state["phase"] == "resuming" and steps and "resume" in active
        ))
        and not any("switch" in step for step in steps)
        and labels["operation"] == lease[1]
        and labels["attempt"] == attempt["nonce"],
        "Changed foreground reservation.",
    )
    place = guidance._json(arguments[4])[0]
    until = min(place["expires_at"], attempt["send_expiry"])
    operation = dict(
        step="terminal", labels=labels,
        input=active["resume"]["id"] if steps else active["accepted_id"],
        prompt=active["prompt_hash"],
        switching=False, provider=attempt["provider"], model=attempt["model"],
        deadline=min(deadline, int(datetime.fromisoformat(until).timestamp() * 1000)),
    )
    signal_seen = None

    def after_exit():
        # Keep the existing stream through a crash, even on a long turn.
        # A closed socket never establishes an idle seat or a completed turn.
        child.join(timeout=continuation.read_timeout(1))
        if child.exitcode not in _CRASHES:
            return "stop"
        _check_lease(fd, lease, inputs)
        require(inputs == _inputs(project, arguments), "Original inputs changed.")
        with guidance._history(lease[0], wait=False) as db:
            dispatch._check_pending(db, lease[1], state["slot"], state)
        fields = guidance._fields(arguments[3], guidance._ASSIGNMENT)
        title = fields["brief"].splitlines()[0]
        settings = dispatch._policy(arguments[0], arguments[2], fields["role"])
        named = dispatch._named_place(place, settings)
        info, events = dispatch._inspect(named, attempt, labels, title, None)
        status = dispatch._turn_status(state, info, events, named, title)
        require(status != "stop", "Turn changed while recovering the dispatcher.")
        return status

    def check():
        nonlocal signal_seen
        cutoff = continuation._inspection_until.get()
        channel.settimeout(continuation.read_timeout(continuation.FOREGROUND_RECHECK))
        try:
            channel.sendall(f"?{cutoff}\n".encode())
            status = stream.read(1)
        except (BrokenPipeError, ConnectionResetError):
            status = b""
        finally:
            channel.settimeout(None)
        if not status:
            return after_exit()
        signal_seen = status
        return {b"r": "running", b"i": "idle"}.get(status, "stop")

    terminal = continuation.foreground(attempt, operation, check)
    if signal_seen != b"x":
        with suppress(BrokenPipeError, ConnectionResetError):
            channel.sendall(json.dumps(terminal).encode() + b"\n")
    # A changed turn or a failed check cannot become recoverable if the
    # dispatcher dies before sending its final receipt. An actual provider
    # interruption still requires reconciliation on the original seat.
    veto = signal_seen not in (None, b"r", b"i", b"e")
    return ((state, terminal) if terminal else None), veto


def _worker(channel, *args, side_work=False):
    """Receive a duplicate of the held lock only through the private socket."""
    parent = multiprocessing.parent_process()
    with channel:
        try:
            ready, fds, _, _ = socket.recv_fds(channel, 1, 1)
        except ConnectionResetError:
            return
        if not ready and not fds:
            return  # The initiating caller exited before transferring the lease.
        require(
            parent is not None and ready == b"+" and len(fds) == 1,
            "No initiating owner.",
        )
        (fd,) = fds
        try:
            os.set_inheritable(fd, False)
            try:
                token = continuation._caller_listener.set(
                    lambda operation, recheck: _listen(channel, operation, recheck)
                )
                try:
                    result = _deliver(fd, *args, parent=parent, **({"side_work": True} if side_work else {}))
                finally:
                    continuation._caller_listener.reset(token)
            except (
                ValueError,
                KeyError,
                OSError,
                sqlite3.Error,
                dispatch.direct.yaml.YAMLError,
            ):
                result = {"status": "held", "operation": "dispatch"}
            # Cancellation can close the receipt channel during a guarded read.
            # Neither side may treat a lost reply as permission for another send.
            with suppress(BrokenPipeError, ConnectionResetError):
                channel.sendall(json.dumps(result).encode())
        finally:
            os.close(fd)


def _protect(fd, *args, side_work=False):
    # Spawn a fresh interpreter, including on platforms where forking with
    # loaded native libraries is unsafe. No CLI flag or stored restart token
    # gives a replacement process authority to keep working.
    context = multiprocessing.get_context("spawn")
    control, remote = socket.socketpair()
    worker_options = {"side_work": True} if side_work else {}
    child = context.Process(
        target=_worker,
        args=(remote, *args),
        **({"kwargs": worker_options} if worker_options else {}),
    )
    with control, remote, closing(child):
        child.start()
        try:
            remote.close()
            socket.send_fds(control, [b"+"], [fd])
            observed = None
            veto = False
            expires = guidance._json(args[1][4])[0]["expires_at"]
            deadline = datetime.fromisoformat(expires).timestamp()
            with control.makefile("rb") as stream:
                while True:
                    left = deadline - time.time()
                    require(left > 0, "Foreground placement expired.")
                    control.settimeout(left)
                    data = stream.readline()
                    if not (data.startswith(b"?") and data.endswith(b"\n")):
                        break
                    require(not veto, "Foreground observation stopped.")
                    observed, veto = _observe_turn(child, control, stream, data[1:], fd, *args)
            child.join(timeout=5)
            require(not child.is_alive(), "Dispatcher did not exit after its receipt.")
        finally:
            if child.is_alive():
                # Caller cleanup must never authorize recovery from this signal.
                child.terminate()
                child.join(timeout=1)
            if child.is_alive():
                child.kill()
                child.join()
        if child.exitcode == 0 and data:
            return json.loads(data)
        # Explicit cancellation, normal refusal and loss of a response are
        # never crash evidence. A transport may have outlived this child.
        require(
            not data and not veto and child.exitcode in _CRASHES,
            "Dispatcher stopped without a recoverable crash.",
        )
        options = {"observed": observed} if observed else {}
        if side_work:
            options["side_work"] = True
        return dict(_deliver(fd, *args, **options), dispatcher_exit=child.exitcode)


def record_acceptance(
    project, message, pin, host, binding, assignment, placement, unavailable, excluded
):
    """Persist only the native acceptance fact after the original caller exits."""
    require(
        project._profile()["source"] == "local"
        and not os.environ.get("PASEO_AGENT_ID")
        and not os.environ.get("PASEO_HOST")
        and guidance._config(pin)[0] == project.identity,
        "Local project required.",
    )
    goal = guidance._fields(assignment, guidance._ASSIGNMENT)["goal_id"]
    lease = project.identity, goal
    with supervision.lease(*lease) as fd:
        require(fd is not None, "This assignment already has a supervisor.")
        inputs = _ledger(project)
        _check_lease(fd, lease, inputs)
        before = dispatch._read_state(*lease, observe=True)
        require(
            before.get("initiator")
            and before.get("owner_required") is True
            and before["phase"] in ("resuming", "accepted")
            and (before.get("recovery") or {}).get("attempts"),
            "Expected a guarded continuation.",
        )
        # Use the passive path even with the lock. It validates the original
        # scope, prior inputs, reserved message and actual first native turn.
        receipt = dispatch.dispatch(
            pin,
            host,
            binding,
            assignment,
            placement,
            unavailable,
            excluded,
            watcher.check_handoff,
            observe=True,
        )
        step = receipt["recovery"]["attempts"][-1]
        transport = step.get("switch") or step.get("resume") or {}
        require(
            receipt["revision"] == before["revision"]
            and receipt["scope"] == before["scope"]
            and receipt["status"] == "reply_observed"
            and step.get("accepted_id") == transport.get("id") == message
            and transport.get("admission"),
            "No matching guarded continuation reply.",
        )
        _check_lease(fd, lease, inputs)
        if before["phase"] == "resuming":
            with guidance._history(project.identity) as db:
                dispatch._check_pending(db, goal, before["slot"], before)
                _check_lease(fd, lease, inputs)
                before.update(
                    recovery=receipt["recovery"],
                    phase="accepted",
                    revision=before["revision"] + 1,
                )
                db.execute(
                    "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
                    (before["revision"], json.dumps(before, sort_keys=True), goal),
                )
                _check_lease(fd, lease, inputs)
        return dict(status="accepted", message_id=message, snapshot=pin.name)


def run(project, pin, host, binding, assignment, placement, unavailable, excluded, *, side_work=False):
    """Hold the assignment lease through definitive exit and one reconciliation."""
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    lease = project.identity, fields["goal_id"]
    arguments = pin, host, binding, assignment, placement, unavailable, excluded
    with supervision.lease(*lease) as fd:
        require(fd is not None, "This assignment already has a supervisor.")
        inputs = _inputs(project, arguments)
        options = {"side_work": True} if side_work else {}
        return _protect(fd, project, arguments, lease, inputs, os.urandom(32), **options)

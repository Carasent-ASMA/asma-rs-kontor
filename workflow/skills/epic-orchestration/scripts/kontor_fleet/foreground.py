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
from contextlib import closing, suppress
from pathlib import Path

from . import dispatch, guidance, supervision, watcher
from .dispatch import require
from .project import _digest, _read_local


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


def _deliver(fd, project, arguments, lease, inputs, key, *, parent=None):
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
    return dispatch._dispatch(
        *arguments,
        watcher.check_handoff,
        lease=lease,
        supervise=True,
        authorize=authorize,
        initiator=key,
        reconcile_only=parent is None,
    )


def _worker(channel, *args):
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
                result = _deliver(fd, *args, parent=parent)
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


def _protect(fd, *args):
    # Spawn a fresh interpreter, including on platforms where forking with
    # loaded native libraries is unsafe. No CLI flag or stored restart token
    # gives a replacement process authority to keep working.
    context = multiprocessing.get_context("spawn")
    control, remote = socket.socketpair()
    child = context.Process(target=_worker, args=(remote, *args))
    with control, remote, closing(child):
        child.start()
        try:
            remote.close()
            socket.send_fds(control, [b"+"], [fd])
            with control.makefile("rb") as stream:
                data = stream.read()
            child.join()
        finally:
            if child.is_alive():
                child.terminate()
                child.join()
        if child.exitcode == 0 and data:
            return json.loads(data)
        # Explicit cancellation, normal refusal and loss of a response are
        # never crash evidence. A transport may have outlived this child.
        require(
            not data and child.exitcode in (-signal.SIGKILL, -signal.SIGSEGV, -signal.SIGBUS),
            "Dispatcher stopped without a recoverable crash.",
        )
        return dict(_deliver(fd, *args), dispatcher_exit=child.exitcode)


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


def run(project, pin, host, binding, assignment, placement, unavailable, excluded):
    """Hold the assignment lease through definitive exit and one reconciliation."""
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    lease = project.identity, fields["goal_id"]
    arguments = pin, host, binding, assignment, placement, unavailable, excluded
    with supervision.lease(*lease) as fd:
        require(fd is not None, "This assignment already has a supervisor.")
        inputs = _inputs(project, arguments)
        return _protect(fd, project, arguments, lease, inputs, os.urandom(32))

"""Recover orphaned direct calls on the existing watcher's tick."""

from __future__ import annotations

import json
import os
import stat
from contextlib import contextmanager
from pathlib import Path

from . import guidance


def parent_identity(parent: str) -> str:
    """Read the native parent session without inheriting its effective identity."""
    from . import continuation

    proof = continuation._native({"agent_id": parent}, {"step": "parent"})
    return guidance._sha(proof.get("parent"))


def registration(path: Path, binding: str) -> str | None:
    """Return a non-secret grant digest for storage, never a bearer credential."""
    return None


@contextmanager
def owner(project: str, goal: str):
    """Process death releases the lease, without PID reuse or time-based takeover."""
    with lease(project, goal) as fd:
        yield fd is not None


@contextmanager
def lease(project: str, goal: str):
    """Keep one open file description until its last foreground holder exits."""
    import fcntl

    root = guidance._state_file(project).parent
    file = root / (guidance._hash([project, goal]) + ".lock")
    fd = os.open(file, os.O_NOFOLLOW | os.O_CREAT | os.O_RDWR | os.O_NONBLOCK, 0o600)
    try:
        info = os.fstat(fd)
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_nlink != 1
            or info.st_mode & 0o077
        ):
            raise ValueError("Invalid direct supervision lease.")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            yield None
        else:
            yield fd
    finally:
        os.close(fd)


def register(db, goal, request):
    # Same transaction as the original send reservation. No prompts, tokens or environment.
    db.execute(
        "CREATE TABLE IF NOT EXISTS supervised (goal TEXT PRIMARY KEY, request TEXT NOT NULL)"
    )
    db.execute("INSERT INTO supervised VALUES (?,?)", (goal, json.dumps(request)))


def pending_review(db, goal):
    """A guidance outcome cannot dispose of a separately bound formal review."""
    if not db.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
    ).fetchone():
        return False
    row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
    if not row:
        return False
    state = json.loads(row[0])
    return "review_binding" in state and "review_disposition" not in state


def retire(project, goal):
    with guidance._history(project) as db:
        if db.execute(
            "SELECT 1 FROM sqlite_master WHERE name='supervised' AND type='table'"
        ).fetchone():
            db.execute("DELETE FROM supervised WHERE goal=?", (goal,))


def sweep(path: Path, check_handoff, check_authority, *, watch_grant=None):
    """At most one observation or recovery decision per orphan per scan. Never launch."""
    from . import dispatch

    if os.environ.get("PASEO_AGENT_ID"):
        raise ValueError("A watcher cannot impersonate another placement owner.")
    check_authority()
    project = guidance._config(path)[0]
    with guidance._history(project) as db:
        if not db.execute(
            "SELECT 1 FROM sqlite_master WHERE name='supervised' AND type='table'"
        ).fetchone():
            return []
        jobs = db.execute("SELECT goal, request FROM supervised ORDER BY rowid").fetchall()
    results = []
    for goal, raw in jobs:
        try:
            request = json.loads(raw)
            pin = Path(request["config"])
            check_authority()
            with owner(project, goal) as acquired:
                if not acquired:
                    continue
                with guidance._history(project) as db:
                    if not db.execute(
                        "SELECT 1 FROM supervised WHERE goal=? AND request=?", (goal, raw)
                    ).fetchone():
                        continue
                    # Keep later work reachable when a slow native read consumes a scan.
                    if len(jobs) > 1:
                        db.execute(
                            "UPDATE supervised SET rowid=(SELECT MAX(rowid)+1 FROM supervised) WHERE goal=?",
                            (goal,),
                        )
                    done = db.execute(
                        "SELECT 1 FROM pins JOIN results USING (assignment_id) WHERE goal_id=?",
                        (goal,),
                    ).fetchone()
                    if done:
                        # Keep only custody, never issue work after a result.
                        if not pending_review(db, goal):
                            db.execute(
                                "DELETE FROM supervised WHERE goal=? AND request=?", (goal, raw)
                            )
                        continue
                state = dispatch._read_state(project, goal)
                recovery = state.get("recovery") or {}
                if state.get("phase") not in (
                    "sending",
                    "accepted",
                    "checking",
                    "resuming",
                ) or recovery.get("watch") != guidance._hash(request):
                    raise ValueError("Changed direct watch.")
                if "reply_proof" in state:
                    # An observation awaits its owner. Check only the local result
                    # on later ticks, never solicit another message or continuation.
                    continue
                try:
                    dispatch._deadline({"expires_at": state["attempts"][-1]["send_expiry"]})
                except dispatch.DispatchError:
                    results.append({"goal_id": goal, "status": "expired"})
                    continue

                def verify():
                    check_authority()
                    grant = (watch_grant or registration)(pin, request["binding"])
                    if (
                        not grant
                        or request["grant"] != grant
                        or guidance._config(pin)[0] != project
                    ):
                        raise ValueError("Watch enrollment changed.")

                def guard(*args):
                    check_handoff(*args)
                    verify()

                verify()

                receipt = dispatch._dispatch(
                    pin,
                    Path(request["host"]),
                    request["binding"],
                    Path(request["assignment"]),
                    Path(request["placement"]),
                    tuple(request["unavailable"]),
                    tuple(request["excluded"]),
                    guard,
                    lease=(project, goal),
                    supervise=True,
                    watch=request,
                    orphan=goal,
                    authorize=verify,
                )
                status = receipt["status"]
        except (ValueError, OSError, TypeError, KeyError, IndexError, AttributeError):
            status = "held"
        results.append({"goal_id": goal, "status": status})
    return results

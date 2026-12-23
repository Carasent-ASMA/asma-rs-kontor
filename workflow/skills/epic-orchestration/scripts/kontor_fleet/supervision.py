"""Recover orphaned direct calls on the existing watcher's tick."""

from __future__ import annotations

import json
import os
import stat
import time
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from pathlib import Path

from . import follow, guidance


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


def protect_review(db):
    """Fence older writers in the same transaction as the first bound reservation."""
    # Do not use executescript here. It commits an open reservation.
    db.execute("""CREATE TABLE IF NOT EXISTS review_writes (
        goal TEXT PRIMARY KEY, effect TEXT NOT NULL)""")
    db.execute("""CREATE TRIGGER IF NOT EXISTS bound_result BEFORE INSERT ON results
        WHEN EXISTS (SELECT 1 FROM pins JOIN dispatch ON goal=goal_id
                     WHERE assignment_id=NEW.assignment_id
                     AND json_type(body,'$.review_binding') IS NOT NULL
                     AND NOT EXISTS (SELECT 1 FROM review_writes
                                     WHERE goal=goal_id AND effect='result'))
        BEGIN SELECT RAISE(ABORT,'Review requires checked settlement'); END""")
    pending = """SELECT 1 FROM dispatch WHERE goal=OLD.goal
        AND json_type(body,'$.review_binding') IS NOT NULL
        AND json_type(body,'$.review_disposition') IS NULL
        AND json_type(body,'$.review_supersession') IS NULL"""
    db.execute(f"""CREATE TRIGGER IF NOT EXISTS bound_slot BEFORE DELETE ON slots
        WHEN EXISTS ({pending})
        BEGIN SELECT RAISE(ABORT,'Pending review holds checkout'); END""")
    db.execute(f"""CREATE TRIGGER IF NOT EXISTS bound_watch BEFORE DELETE ON supervised
        WHEN EXISTS ({pending}) AND NOT EXISTS (
            SELECT 1 FROM review_writes WHERE goal=OLD.goal AND effect='withdraw')
        BEGIN SELECT RAISE(ABORT,'Pending review requires explicit withdrawal'); END""")


def withdraw(db, goal, *, expected=None):
    with guidance._review_write(db, goal, "withdraw"):
        if expected is None:
            return db.execute("DELETE FROM supervised WHERE goal=?", (goal,)).rowcount
        return db.execute(
            "DELETE FROM supervised WHERE goal=? AND request=?", (goal, json.dumps(expected))
        ).rowcount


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
    return (
        "review_binding" in state
        and "review_disposition" not in state
        and "review_supersession" not in state
    )


def retire(project, goal, *, interrupted=None):
    with guidance._history(project) as db:
        if db.execute(
            "SELECT 1 FROM sqlite_master WHERE name='supervised' AND type='table'"
        ).fetchone():
            if interrupted is not None and pending_review(db, goal):
                # A stopped caller must not wake anyone. Keep only the original
                # registration for receipt reconciliation under its live grant.
                row = db.execute(
                    "SELECT revision,body FROM dispatch JOIN supervised USING(goal) "
                    "WHERE goal=? AND request=?",
                    (goal, json.dumps(interrupted)),
                ).fetchone()
                if not row:
                    return
                state = json.loads(row[1])
                if state["revision"] != row[0] or state.get("review_paused"):
                    return
                state.update(review_paused=True, revision=row[0] + 1)
                db.execute(
                    "UPDATE dispatch SET revision=?,body=? WHERE goal=?",
                    (state["revision"], json.dumps(state, sort_keys=True), goal),
                )
                return
            withdraw(db, goal)


def sweep(path: Path, check_handoff, check_authority, *, watch_grant=None, review_target=None):
    """At most one observation or recovery decision per orphan per scan. Never launch."""
    from . import dispatch, notice

    if os.environ.get("PASEO_AGENT_ID"):
        raise ValueError("A watcher cannot impersonate another placement owner.")
    # Leave headroom for admission, checkout and proof within the host tick.
    # Never extend a listener when other enrolled jobs are sharing the scan.
    scan_until = time.monotonic() + 60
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
            with owner(project, goal) as acquired:
                if not acquired:
                    continue

                # The live supervisor checks its delegation on every call.
                # Adapters without a digest must validate the retained binding.
                grant = check_authority()
                if grant is None:
                    grant = (watch_grant or registration)(pin, request["binding"])
                if not grant or request["grant"] != grant:
                    raise ValueError("Watch enrollment changed.")
                # Defer a busy ledger to the next scan instead of using a stale check.
                with guidance._history(project, wait=False) as db:
                    if not db.execute(
                        "SELECT 1 FROM supervised WHERE goal=? AND request=?", (goal, raw)
                    ).fetchone():
                        continue
                    row = db.execute(
                        "SELECT revision,body FROM dispatch WHERE goal=?", (goal,)
                    ).fetchone()
                    if not row:
                        raise ValueError("Missing watch reservation.")
                    state = json.loads(row[1])
                    recovery = state.get("recovery") or {}
                    if (
                        request["goal_id"] != goal
                        or state["revision"] != row[0]
                        or recovery.get("watch") != guidance._hash(request)
                    ):
                        raise ValueError("Changed direct watch.")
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
                    # Retain only review custody. Never issue work after a result.
                    if done and not pending_review(db, goal):
                        db.execute("DELETE FROM supervised WHERE goal=? AND request=?", (goal, raw))
                        continue
                if "supersession_intent" in state:
                    results.append({"goal_id": goal, "status": "owner_reconciliation"})
                    continue
                if state.get("phase") not in (
                    "sending",
                    "accepted",
                    "checking",
                    "resuming",
                ):
                    raise ValueError("Changed direct watch.")

                def verify():
                    check_authority()
                    grant = (
                        watch_grant(pin, request["binding"], Path(request["host"]))
                        if watch_grant else registration(pin, request["binding"])
                    )
                    if (
                        not grant
                        or request["grant"] != grant
                        or guidance._config(pin)[0] != project
                    ):
                        raise ValueError("Watch enrollment changed.")

                def guard(*args):
                    check_handoff(*args)
                    verify()

                if "reply_proof" in state:
                    # Only an originally bound notice may reach the owner.
                    # Never issue another assignment after the first reply.
                    status = notice.reconcile(project, goal, state, request, verify, review_target)
                    if status:
                        results.append({"goal_id": goal, "status": status})
                    continue
                if done:
                    raise ValueError("Settled review without a matching observation.")
                ordinary = "parent" in request and "review_binding" not in state
                worker = None
                lead = None
                confirmed = False
                snapshot = None
                now = datetime.now(timezone.utc) if ordinary else None
                if ordinary and follow.valid_agent_id(request["parent"]):
                    try:
                        raw_worker = dispatch._effective(state)["agent_id"]
                        if follow.valid_agent_id(raw_worker):
                            worker = follow.current(raw_worker)
                            lead = follow.current(request["parent"])
                    except Exception:
                        worker = lead = None
                    if worker is not None and lead is not None:
                        try:
                            with guidance._history(project, wait=False) as db:
                                saved = None
                                if db.execute(
                                    "SELECT 1 FROM sqlite_master "
                                    "WHERE name='lead_follow' AND type='table'"
                                ).fetchone():
                                    pair = db.execute(
                                        "SELECT lead, worker FROM lead_follow WHERE goal=?", (goal,)
                                    ).fetchone()
                                    saved = tuple(pair) if pair else None
                            if saved == (lead, worker):
                                confirmed = True
                            elif follow.subscribe(lead, worker):
                                with guidance._history(project, wait=False) as db:
                                    db.execute(
                                        """CREATE TABLE IF NOT EXISTS lead_follow (
                                            goal TEXT PRIMARY KEY, lead TEXT NOT NULL,
                                            worker TEXT NOT NULL)"""
                                    )
                                    db.execute(
                                        "INSERT OR REPLACE INTO lead_follow VALUES (?,?,?)",
                                        (goal, lead, worker),
                                    )
                                confirmed = True
                        except Exception:
                            confirmed = False
                if ordinary and confirmed:
                    try:
                        snapshot = follow.worker_status(lead, worker)
                    except Exception:
                        snapshot = None
                    if isinstance(snapshot, dict) and snapshot.get("id") == worker:
                        try:
                            if (
                                snapshot.get("status") == "idle"
                                and snapshot.get("background_count", 0) > 0
                                and now - snapshot["updated_at"] >= timedelta(minutes=15)
                            ):
                                with guidance._history(project, wait=False) as db:
                                    already = False
                                    if db.execute(
                                        "SELECT 1 FROM sqlite_master "
                                        "WHERE name='lead_follow_notice' AND type='table'"
                                    ).fetchone():
                                        already = bool(
                                            db.execute(
                                                "SELECT 1 FROM lead_follow_notice "
                                                "WHERE goal=? AND lead=? AND worker=?",
                                                (goal, lead, worker),
                                            ).fetchone()
                                        )
                                if not already and follow.notify(lead, worker):
                                    with guidance._history(project, wait=False) as db:
                                        db.execute(
                                            """CREATE TABLE IF NOT EXISTS lead_follow_notice (
                                                goal TEXT NOT NULL, lead TEXT NOT NULL,
                                                worker TEXT NOT NULL,
                                                PRIMARY KEY (goal, lead, worker))"""
                                        )
                                        db.execute(
                                            "INSERT OR IGNORE INTO lead_follow_notice "
                                            "VALUES (?,?,?)",
                                            (goal, lead, worker),
                                        )
                        except Exception:
                            pass
                # A send deadline never authorizes another attempt. A bound
                # review can still yield a committed original reply afterward.
                receipt_only = bool(state.get("review_paused"))
                try:
                    dispatch._deadline({"expires_at": state["attempts"][-1]["send_expiry"]})
                except dispatch.DispatchError:
                    if not state.get("review_binding"):
                        stopped = False
                        if ordinary and confirmed and isinstance(snapshot, dict):
                            try:
                                stopped = (
                                    snapshot.get("id") == worker
                                    and snapshot.get("status") in ("idle", "closed", "error")
                                    and snapshot.get("pending_permissions") == []
                                    and snapshot.get("background_count") == 0
                                    and now - snapshot["updated_at"] >= timedelta(minutes=10)
                                )
                            except Exception:
                                stopped = False
                        if stopped:
                            try:
                                with guidance._history(project, wait=False) as db:
                                    withdraw(db, goal)
                            except Exception:
                                pass
                        results.append({"goal_id": goal, "status": "expired"})
                        continue
                    receipt_only = True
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
                    supervise=not receipt_only,
                    watch=request,
                    orphan=goal,
                    scan_until=scan_until if len(jobs) == 1 else None,
                    authorize=verify,
                )
                status = receipt["status"]
        except (ValueError, OSError, TypeError, KeyError, IndexError, AttributeError):
            status = "held"
        results.append({"goal_id": goal, "status": status})
    return results

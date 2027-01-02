"""Recover orphaned direct calls on the existing watcher's tick."""

from __future__ import annotations

import json
import os
import stat
import time
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from pathlib import Path

from . import delivery, follow, guidance, recovery_events


def parent_identity(parent: str, expected: str | None = None) -> str:
    """Read the assigned Paseo chat. Only legacy pins need a route history check."""
    from . import continuation

    operation = {"step": "parent"}
    if expected:
        operation["expected"] = guidance._sha(expected)
    proof = continuation._native({"agent_id": parent}, operation)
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
    from . import handoff
    db.execute("INSERT INTO supervised VALUES (?,?)", (goal, json.dumps(request)))
    handoff.reserved(db, goal)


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


class _VerifyRaised(Exception):
    def __init__(self, error: Exception):
        self.error = error


def _verified(verify):
    try:
        verify()
    except Exception as error:
        raise _VerifyRaised(error) from error


def _follow_job(project, goal, request, state, expired, verify, until, *, moved):
    """Keep the lead pair current, notify stuck background work, allow withdrawal."""
    from . import dispatch

    if "parent" not in request or "review_binding" in state:
        return False
    try:
        deadline = datetime.strptime(
            state["attempts"][-1]["send_expiry"], "%Y-%m-%dT%H:%M:%SZ"
        ).replace(tzinfo=timezone.utc)
        stale = datetime.now(timezone.utc) - deadline > timedelta(hours=24)
    except (KeyError, IndexError, TypeError, ValueError):
        stale = False
    if stale:
        _verified(verify)
        return True
    if until is not None and time.monotonic() >= until:
        return False
    if not follow.valid_agent_id(request["parent"]):
        return False
    raw_worker = dispatch._effective(state)["agent_id"]
    if not follow.valid_agent_id(raw_worker):
        return False
    if until is not None and time.monotonic() >= until:
        return False
    worker = follow.current(moved.get(goal, raw_worker), until)
    if worker is None:
        return False
    if worker != moved.get(goal, raw_worker):
        # The provider already moved this operation. Follow its lead and
        # status, but never resume or switch the old worker as well.
        if worker == raw_worker or not follow.valid_agent_id(worker):
            return False
        moved[goal] = worker
        with guidance._history(project, wait=False) as db:
            db.execute("""CREATE TABLE IF NOT EXISTS provider_moves (
                goal TEXT PRIMARY KEY, original TEXT NOT NULL, worker TEXT NOT NULL)""")
            db.execute("INSERT OR REPLACE INTO provider_moves VALUES (?,?,?)",
                       (goal, raw_worker, worker))
    if until is not None and time.monotonic() >= until:
        return False
    lead = follow.current(request["parent"], until)
    if lead is None or (state.get("delivery") and lead != request["parent"]):
        return False
    if until is not None and time.monotonic() >= until:
        return False
    with guidance._history(project, wait=False) as db:
        saved = None
        if db.execute(
            "SELECT 1 FROM sqlite_master WHERE name='lead_follow' AND type='table'"
        ).fetchone():
            pair = db.execute(
                "SELECT lead, worker FROM lead_follow WHERE goal=?", (goal,)
            ).fetchone()
            saved = tuple(pair) if pair else None
    if state.get("delivery") and saved != (lead, worker):
        _verified(verify)
        delivery.check_notice(project, goal, state, request)
        if parent_identity(lead, request["parent_proof"]) != request["parent_proof"]:
            return False
    if saved == (lead, worker):
        confirmed = True
    elif follow.subscribe(lead, worker, until):
        confirmed = True
        with guidance._history(project, wait=False) as db:
            db.execute(
                """CREATE TABLE IF NOT EXISTS lead_follow (
                    goal TEXT PRIMARY KEY, lead TEXT NOT NULL, worker TEXT NOT NULL)"""
            )
            db.execute(
                "INSERT OR REPLACE INTO lead_follow VALUES (?,?,?)",
                (goal, lead, worker),
            )
    else:
        confirmed = False
    if not confirmed:
        return False
    snapshot = follow.worker_status(lead, worker, until)
    if not isinstance(snapshot, dict) or snapshot.get("id") != worker:
        return False
    now = datetime.now(timezone.utc)
    updated = snapshot.get("updated_at")
    if not isinstance(updated, datetime) or updated.tzinfo is None:
        return False
    count = snapshot.get("background_count")
    if type(count) is not int or count < 0:
        return False
    if state.get("delivery"):
        # The durable outbox is the sole sender for these leads, including
        # closed, idle or background workers whose completion event was lost.
        if snapshot.get("pending_permissions") == []:
            if count > 0 and now - updated >= timedelta(minutes=15):
                return "no_progress"
            if count == 0 and snapshot.get("status") in ("idle", "closed", "error"):
                if now - updated >= timedelta(minutes=5):
                    return "history_unconfirmed"
        return False

    def notice(table, kind, activity=None):
        query = "goal=? AND lead=? AND worker=?"
        key = (goal, lead, worker)
        if activity is not None:
            query += " AND updated_at=?"
            key += (activity,)
        with guidance._history(project, wait=False) as db:
            already = False
            if db.execute(
                "SELECT 1 FROM sqlite_master WHERE name=? AND type='table'", (table,)
            ).fetchone():
                already = bool(
                    db.execute(f"SELECT 1 FROM {table} WHERE {query}", key).fetchone()
                )
        if already:
            return True
        _verified(verify)
        if kind == "background":
            sent = follow.notify(lead, worker, until)
        else:
            sent = follow.notify(lead, worker, until, kind=kind)
        if not sent:
            return False
        with guidance._history(project, wait=True) as db:
            if activity is None:
                db.execute(
                    f"""CREATE TABLE IF NOT EXISTS {table} (
                        goal TEXT NOT NULL, lead TEXT NOT NULL,
                        worker TEXT NOT NULL,
                        PRIMARY KEY (goal, lead, worker))"""
                )
                db.execute(
                    f"INSERT OR IGNORE INTO {table} VALUES (?,?,?)",
                    (goal, lead, worker),
                )
            else:
                db.execute(
                    f"""CREATE TABLE IF NOT EXISTS {table} (
                        goal TEXT NOT NULL, lead TEXT NOT NULL,
                        worker TEXT NOT NULL, updated_at TEXT NOT NULL,
                        PRIMARY KEY (goal, lead, worker, updated_at))"""
                )
                db.execute(
                    f"INSERT OR IGNORE INTO {table} VALUES (?,?,?,?)",
                    (goal, lead, worker, activity),
                )
        return True

    if (
        snapshot.get("status") == "idle"
        and count > 0
        and now - updated >= timedelta(minutes=15)
    ):
        notice("lead_follow_notice", "background")
    if (
        snapshot.get("status") == "closed"
        and snapshot.get("pending_permissions") == []
        and count == 0
        and now - updated >= timedelta(minutes=5)
    ):
        if not notice("lead_follow_closed_notice", "closed", updated.isoformat()):
            return False
    if expired and (
        snapshot.get("status") in ("idle", "closed", "error")
        and snapshot.get("pending_permissions") == []
        and count == 0
        and now - updated >= timedelta(minutes=10)
    ):
        _verified(verify)
        return True
    return False


def _retire_stopped_review(project, goal, state, request, done, reason):
    """A terminal stop leaves the receipt local. Preserve any uncertain send."""
    token = state["delivery"]
    # Serialize retirement with a new Start or a reopened Goal.
    with owner(project, "publish-" + token["id"]) as held:
        if not held:
            return
        delivery._read(token["id"], expected=token.get("terms_hash"), envelope=True, publisher_status=reason)
        with guidance._history(project, wait=False) as db:
            if (recovery_events.settlement(db, goal) == done and recovery_events.settled_review(db, state)
                    and not db.execute("SELECT 1 FROM recovery_events WHERE goal=? AND notice='reserved'",
                                       (goal,)).fetchone()):
                withdraw(db, goal, expected=request)


def sweep(path: Path, check_handoff, check_authority, *, watch_grant=None, review_target=None,
          enroll=None):
    """Observe orphan orders and advance only already delegated, currently authorised handoffs."""
    from . import dispatch, handoff, notice

    if os.environ.get("PASEO_AGENT_ID"):
        raise ValueError("A watcher cannot impersonate another placement owner.")
    # Leave headroom for admission, checkout and proof within the host tick.
    # Never extend a listener when other enrolled jobs are sharing the scan.
    started = time.monotonic()
    scan_until = started + 60
    follow_left = 10.0
    check_authority()
    project = guidance._config(path)[0]
    with guidance._history(project) as db:
        jobs = (db.execute("SELECT goal, request FROM supervised ORDER BY rowid").fetchall()
                if handoff._table(db, "supervised") else [])
    results = []
    listing = {}
    moved = {}
    for goal, raw in jobs:
        if time.monotonic() >= scan_until:
            break
        try:
            request = json.loads(raw)
            pin = Path(request["config"])
            with owner(project, goal) as acquired:
                if not acquired:
                    continue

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
                    durable = bool(state.get("delivery"))
                    placing = durable and state.get("phase") in ("placing", "capacity")
                    watch = guidance._hash(request)
                    if (
                        request["goal_id"] != goal
                        or state["revision"] != row[0]
                        or (not placing and recovery.get("watch") != watch)
                        or (durable and (state.get("watch_intent") != watch
                                         or "review_binding" in state or not request.get("parent")))
                    ):
                        raise ValueError("Changed direct watch.")
                    # Rotate only verified reservations. A slow grant check
                    # must not starve a later job, even when the grant fails.
                    if len(jobs) > 1:
                        db.execute(
                            "UPDATE supervised SET rowid=(SELECT MAX(rowid)+1 FROM supervised) "
                            "WHERE goal=? AND request=?", (goal, raw),
                        )
                # The live supervisor checks its delegation on every call.
                # Adapters without a digest must validate the retained binding.
                grant = check_authority()
                if grant is None:
                    grant = (watch_grant or registration)(pin, request["binding"])
                if not grant or request["grant"] != grant:
                    if grant and enroll and durable and state["delivery"].get("lifecycle"):
                        with guidance._history(project, wait=False) as db:
                            if handoff.retire_renewed(db, goal, state, request, grant):
                                continue
                    raise ValueError("Watch enrollment changed.")
                with guidance._history(project, wait=False) as db:
                    # The grant check ran outside the transaction. Reconfirm
                    # both stored inputs before retiring or following work.
                    if not db.execute(
                        "SELECT 1 FROM supervised JOIN dispatch USING(goal) "
                        "WHERE goal=? AND request=? AND revision=? AND body=?",
                        (goal, raw, row[0], row[1]),
                    ).fetchone():
                        continue
                    # A missing listing on a later scan cannot make the old
                    # worker current again. A fresh placement has its own ID.
                    if not placing and "parent" in request and "review_binding" not in state and db.execute(
                        "SELECT 1 FROM sqlite_master WHERE name='provider_moves' AND type='table'"
                    ).fetchone():
                        prior = db.execute(
                            "SELECT worker FROM provider_moves WHERE goal=? AND original=?",
                            (goal, dispatch._effective(state).get("agent_id")),
                        ).fetchone()
                        if prior:
                            moved[goal] = prior[0]
                    from . import containment
                    protected = containment._existing(db, order=goal) if durable else None
                    done = recovery_events.settlement(db, goal) if durable else db.execute(
                        "SELECT 1 FROM pins JOIN results USING (assignment_id) WHERE goal_id=?",
                        (goal,),
                    ).fetchone()
                    # Settlement stores a separate evidence pointer before this
                    # original watch retires. A transferred slot belongs to the
                    # independent check, so the old builder can no longer act.
                    if not done and durable and state.get("correction_proof") and db.execute("""
                        SELECT 1 FROM dispatch d JOIN slots s USING(goal) WHERE s.slot=?
                        AND json_extract(d.body,'$.delivery.review.handover')=?
                        AND json_extract(d.body,'$.delivery.review.writer_state')=?
                    """, (state["slot"], goal, guidance._hash(state))).fetchone():
                        results.append(dict(goal_id=goal, status="independent_check"))
                        continue
                    if done and not pending_review(db, goal) and (
                        not durable or (done[0] == "verified" and not recovery_events.settled_review(db, state))
                        or not db.execute(
                            "SELECT 1 FROM slots WHERE slot=? AND goal=?", (state["slot"], goal)
                        ).fetchone()
                    ):
                        db.execute("DELETE FROM supervised WHERE goal=? AND request=?", (goal, raw))
                        continue
                if protected:
                    try:
                        observation = containment.observe(project, protected)
                    except delivery.Hold as error:
                        observation = error.fact
                    results.append(dict(goal_id=goal, **observation))
                    continue
                if "supersession_intent" in state:
                    results.append({"goal_id": goal, "status": "owner_reconciliation"})
                    continue
                if not placing and state.get("phase") not in (
                    "sending",
                    "accepted",
                    "checking",
                    "resuming",
                ):
                    raise ValueError("Changed direct watch.")

                def verify():
                    current_grant = check_authority()
                    if current_grant is not None and current_grant != request["grant"]:
                        raise ValueError("Watch authority changed.")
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

                if durable:
                    verify()
                    decision = delivery.reconcile(project, goal, state, request)
                    if (not done and state["delivery"].get("terms_hash")
                            and decision["reason"] == "lease_expired" and state["phase"] == "accepted"
                            and goal not in moved and not state.get("reply_proof")):
                        from . import delegation
                        try:
                            state = delegation.renew(project, goal, state, request, verify)
                        except (ValueError, OSError):
                            pass  # Retain the hold until the original native input can be proved.
                        else:
                            decision = delivery.reconcile(project, goal, state, request)

                    def report(status):
                        return recovery_events.report(
                            project, goal, request, decision, done, status, verify
                        )

                    if placing and request.get("handoff") and decision["status"] == "active" and not done:
                        # The bounded pass below re-enters only this exact reservation.
                        continue
                    if done or placing or decision["status"] != "active":
                        status = decision["status"]
                        if status == "active":
                            status = "independent_result" if done else state["phase"]
                        item = report(status)
                        results.append(item)
                        if done and item["recovery"]["notice"] in ("observed", "queued"):
                            with guidance._history(project, wait=False) as db:
                                if recovery_events.settlement(db, goal) == done:
                                    withdraw(db, goal, expected=request)
                        elif (done and done[0] == "verified" and status == "terminal"
                              and item["recovery"]["notice"] == "local"):
                            _retire_stopped_review(project, goal, state, request, done, decision["reason"])
                        continue

                sealed_parent = (
                    "reply_proof" in state and state.get("parent_delivery")
                    and not state.get("separation_review") and "review_binding" not in state
                )
                if "reply_proof" in state and not sealed_parent:
                    # Only an originally bound notice may reach the owner.
                    # Never issue another assignment after the first reply.
                    status = notice.reconcile(project, goal, state, request, verify, review_target)
                    if status:
                        results.append({"goal_id": goal, "status": status})
                    continue
                if done:
                    raise ValueError("Settled review without a matching observation.")
                # A send deadline never authorizes another attempt. A bound
                # review can still yield a committed original reply afterward.
                receipt_only = bool(state.get("review_paused"))
                expired = False
                try:
                    dispatch._deadline({"expires_at": state["attempts"][-1]["send_expiry"]})
                except dispatch.DispatchError:
                    if not state.get("review_binding"):
                        expired = True
                    else:
                        receipt_only = True
                follow_started = time.monotonic()
                try:
                    withdrawable = _follow_job(
                        project,
                        goal,
                        request,
                        state,
                        expired,
                        verify,
                        follow_started + min(follow_left, 4.0),
                        moved=moved,
                    )
                except _VerifyRaised as failure:
                    raise failure.error
                except Exception:
                    withdrawable = False
                finally:
                    follow_left -= time.monotonic() - follow_started
                if expired:
                    if durable:
                        results.append(report("held"))
                        continue
                    with guidance._history(project, wait=False) as db:
                        recovery_events.legacy_expiry(db, project, goal, state, request)
                        if withdrawable:
                            withdraw(db, goal, expected=request)
                    results.append({"goal_id": goal, "status": "expired"})
                    continue
                verify()

                if sealed_parent:
                    if durable and handoff.adverse(project, goal, state, request, verify):
                        results.append(dict(goal_id=goal, status="independent_rejection"))
                        continue
                    # Keep the lead subscribed until independent settlement.
                    # An observed reply never authorizes another worker input.
                    if durable:
                        results.append(report("reply_observed"))
                    continue
                if goal in moved:
                    results.append(report("provider_continuation") if durable else
                                   {"goal_id": goal, "status": "provider_continuation"})
                    continue
                shared = dispatch._listing.set(listing)
                try:
                    with dispatch._watcher_order(goal, request):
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
                            side_work=bool(request.get("side_work")),
                        )
                except delivery.Hold as error:
                    if not durable:
                        raise
                    decision = error.fact
                    receipt = {"status": decision["status"]}
                except (ValueError, OSError):
                    if not durable:
                        raise
                    receipt = {"status": "held"}
                finally:
                    dispatch._listing.reset(shared)
                status = receipt["status"]
                if durable:
                    if (status == "accepted" and isinstance(withdrawable, str)
                            and receipt.get("revision", state["revision"]) == state["revision"]):
                        status = withdrawable
                    results.append(report(status))
                    continue
        except (ValueError, OSError, TypeError, KeyError, IndexError, AttributeError):
            status = "held"
        results.append({"goal_id": goal, "status": status})
    if enroll and watch_grant:
        results.extend(handoff.advance(project, check_handoff, check_authority, enroll, scan_until))
    return results


def _recovery_source(db, goal, state):
    """Return the last independently rejected supervisor in this exact slot.

    This is an admission check for a new owner-issued Fleet placement.
    A watcher cannot call it to grant or transfer ownership.
    """
    source = state["supervisor_predecessor"]
    row = db.execute("""
        SELECT d.goal, d.body, p.prompt_hash, r.outcome, r.evidence_hash,
               a.original_evidence_hash, a.evidence_hash
          FROM dispatch d JOIN pins p ON p.goal_id=d.goal
          JOIN results r USING(assignment_id)
          LEFT JOIN reassessments a USING(assignment_id)
         WHERE p.assignment_id=? AND d.goal!=?
           AND json_extract(d.body,'$.slot')=?
           AND NOT EXISTS (SELECT 1 FROM dispatch newer
             WHERE newer.rowid>d.rowid AND newer.goal!=?
               AND json_extract(newer.body,'$.slot')=?
               AND json_extract(newer.body,'$.supervisor_scope') IS NOT NULL)
        """, (source, goal, state["slot"], goal, state["slot"])).fetchone()
    if not row:
        raise ValueError("Require the last settled supervisor assignment.")
    prior_goal, raw, prompt, result, digest, original, adverse = row
    prior = json.loads(raw)
    guidance._sha(digest)
    if adverse is not None:
        guidance._sha(adverse)
    attempt = prior["attempts"][-1]
    if (prior.get("supervisor_predecessor") or prior.get("phase") != "accepted"
            or not prior.get("parent_delivery")
            or not prior.get("watch_intent")
            or prior["watch_intent"] != prior["recovery"].get("watch")
            or prior.get("supervisor_scope") != state["supervisor_scope"]
            or attempt["assignment_id"] != source or attempt["prompt_hash"] != prompt
            or not attempt.get("accepted_id")
            or not follow.valid_agent_id(attempt.get("agent_id"))
            or not ((result == "failed" and adverse is None)
                    or (result == "verified" and original == digest and adverse))):
        raise ValueError("Reconcile the rejected supervisor and original placement authority.")
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='provider_moves'").fetchone():
        if db.execute("SELECT 1 FROM provider_moves WHERE goal=?", (prior_goal,)).fetchone():
            raise ValueError("Reconcile the supervisor's provider continuation.")
    return attempt


def check_supervisor(project, goal, state, place, role, *, ready=None):
    """Require positive evidence of retirement before using the existing launch path."""
    from . import dispatch

    with guidance._history(project, wait=False) as db:
        source = _recovery_source(db, goal, state)
    expiry = dispatch._utc_deadline(place["expires_at"], "Invalid supervisor deadline.")
    for field in ("placement_expiry", "send_expiry"):
        if expiry > dispatch._utc_deadline(source[field], "Missing original supervisor deadline."):
            raise ValueError("A supervisor recovery cannot extend the original deadline.")
    previous = source["agent_id"]
    if source.get("work_key") != [role, place["task"]]:
        raise ValueError("Supervisor task or role changed.")
    rows = dispatch._rows("ls", "-a", "-g", "--background")
    old = [row for row in rows if row.get("id") == previous]
    if (len(old) != 1 or old[0].get("workspaceId") != place["workspace_id"]
            or old[0].get("status") != "closed" or not old[0].get("archivedAt")
            or dispatch._working(old[0]) or old[0].get("waitingOn") != 0):
        raise ValueError("Resume or reconcile the prior supervisor before replacement.")
    info = dispatch._paseo("inspect", previous)
    if (not isinstance(info, dict) or info.get("Id") != previous
            or info.get("Archived") is not True or info.get("Status") != "closed"
            or info.get("PendingPermissions") != []):
        raise ValueError("Supervisor retirement or permission state is unconfirmed.")
    for row in rows:
        labels = row.get("labels") or {}
        if labels.get("zerosub.continued-from") == previous:
            raise ValueError("Reconcile the supervisor's provider continuation.")
        if row.get("id") in (previous, ready):
            continue
        if (row.get("workspaceId") == place["workspace_id"]
                and labels.get("role") in ("LSA", "TPM")
                and (row.get("status") != "closed" or not row.get("archivedAt")
                     or dispatch._working(row) or row.get("waitingOn") != 0)):
            raise ValueError("A live supervisor requires reuse or reconciliation.")

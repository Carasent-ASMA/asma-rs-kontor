"""Submit one newly admitted, routine team assignment using the native Paseo CLI.

Only the authorized placement owner invokes this command. A fleet proposal is
never a launch grant. Readiness receives no work. An ambiguous launch or send
is reconciled by identity and cannot cause a second attempt.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import tempfile
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path

from . import continuation, direct, guidance, supervision

# Only these native adapters provide independent first-turn payload evidence.
_SWITCH_DESTINATIONS = {"codex", "claude"}
_SWITCH_REASONS = {"capacity", "handoff", "pool_exhausted"}
_SWITCH_READBACK_SECONDS = 15


class DispatchError(ValueError):
    """Placement or delivery needs reconciliation by the existing owner."""


def require(ok: object, reason: str) -> None:
    if not ok:
        raise DispatchError(reason)


def _paseo(*args: str) -> object:
    command = ["paseo", *args, "--json"]
    try:
        return direct._query(command)
    except direct.DirectRouteError:
        # Re-read a transiently unavailable native view. Never replay an effect.
        if args[0] not in {"project", "workspace", "ls", "inspect", "logs"}:
            raise
        return direct._query(command, timeout=direct.MAX_AGE)


def _rows(*args: str) -> list[dict]:
    rows = _paseo(*args)
    require(isinstance(rows, list), "Expected native placement records.")
    return [direct._mapping(row) for row in rows]


def _sha(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def _workspace(place: dict) -> None:
    project = place.get("project_name", "ESW • " + place["epic"])
    space = "TSW • " + place["task"]
    projects = [r["projectId"] for r in _rows("project", "ls") if r.get("name") == project]
    require(projects == [place["project_id"]], "Project identity changed.")
    rows = [
        r
        for r in _rows("workspace", "ls")
        if r.get("project") == project and r.get("name") == space
    ]
    require(
        len(rows) == 1
        and rows[0].get("workspaceId") == place["workspace_id"]
        and rows[0].get("isolation") == "worktree"
        and rows[0].get("cwd") == place["cwd"],
        "Workspace identity changed.",
    )
    root = Path(place["cwd"])
    require(
        root.is_absolute() and root.resolve(strict=True) == root and (root / ".git").is_file(),
        "A dedicated worktree is required.",
    )


def _checkout(place: dict) -> None:
    _workspace(place)
    require(
        not any(
            k in {"GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"}
            for k in os.environ
        ),
        "Inherited Git checkout override.",
    )
    command = ["git", "-C", place["cwd"], "--no-optional-locks"]
    try:
        head = subprocess.check_output(command + ["rev-parse", "HEAD"], timeout=10)
        dirty = subprocess.check_output(command + ["status", "--porcelain"], timeout=10)
    except (OSError, subprocess.SubprocessError):
        raise DispatchError("Cannot verify the assigned checkout.") from None
    require(
        head.decode().strip() == place["commit"] and not dirty,
        "Checkout changed. Preserve work.",
    )


def _deadline(place: dict) -> None:
    expiry = datetime.strptime(place["expires_at"], "%Y-%m-%dT%H:%M:%SZ").replace(
        tzinfo=timezone.utc
    )
    require(datetime.now(timezone.utc) < expiry, "Placement window expired.")


def _read_state(project: str, goal: str) -> dict:
    with guidance._history(project) as db:
        db.execute("""CREATE TABLE IF NOT EXISTS dispatch (
            goal TEXT PRIMARY KEY, revision INTEGER NOT NULL, body TEXT NOT NULL)""")
        row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
        return json.loads(row[0]) if row else {"revision": 0, "attempts": []}


def _save(project: str, goal: str, state: dict, phase: str, *, watch=None) -> None:
    """A compare-and-set before each effect. Do not hold a transaction over the network."""
    revision = state["revision"]
    state.update(phase=phase, revision=revision + 1)
    # Never queue a validated continuation behind another writer. On contention
    # the last durable phase remains checking and the next owner revalidates.
    with guidance._history(project, wait=phase != "resuming") as db:
        if phase in {"placing", "sending", "checking", "resuming"}:
            require(
                not db.execute(
                    "SELECT 1 FROM pins JOIN results USING(assignment_id) WHERE goal_id=?",
                    (goal,),
                ).fetchone(),
                "This goal already has a result.",
            )
        if phase == "sending" and watch:
            supervision.register(db, goal, watch)
        if phase == "placing" and watch:
            # A verified pre-call refusal rolls back only our own enrollment.
            require(
                db.execute(
                    "DELETE FROM supervised WHERE goal=? AND request=?",
                    (goal, json.dumps(watch)),
                ).rowcount == 1,
                "Supervision reservation changed.",
            )
        if phase in {"checking", "resuming"} or (phase == "sending" and "slot" in state):
            require(
                db.execute("SELECT goal FROM slots WHERE slot=?", (state["slot"],)).fetchone()
                == (goal,),
                "Checkout ownership changed.",
            )
        if "slot" in state and phase == "placing":
            db.execute("CREATE TABLE IF NOT EXISTS slots (slot TEXT PRIMARY KEY, goal TEXT)")
            db.execute(
                """DELETE FROM slots WHERE slot=? AND goal IN
                (SELECT goal_id FROM pins JOIN results USING(assignment_id))""",
                (state["slot"],),
            )
            if not revision:
                db.execute("INSERT OR IGNORE INTO slots VALUES (?,?)", (state["slot"], goal))
            require(
                db.execute("SELECT goal FROM slots WHERE slot=?", (state["slot"],)).fetchone()
                == (goal,),
                "Another assignment holds this checkout. Reconcile its outcome.",
            )
        body = json.dumps(state, sort_keys=True)
        if revision:
            cursor = db.execute(
                "UPDATE dispatch SET revision=?, body=? WHERE goal=? AND revision=?",
                (revision + 1, body, goal, revision),
            )
        else:
            cursor = db.execute("INSERT OR IGNORE INTO dispatch VALUES (?,1,?)", (goal, body))
        require(
            cursor.rowcount == 1,
            "Another coordinator advanced this assignment. Reconcile.",
        )


def _native(goal: str) -> list[dict]:
    return _rows("ls", "-a", "-g", "--label", "operation=" + goal)


def _vacant(
    place: dict,
    role: str,
    failed: set[str],
    ready: str | None = None,
    *,
    expected: str = "idle",
) -> None:
    seats = _rows("ls", "-g", "--background")
    for seat in seats:
        if seat.get("workspaceId") != place["workspace_id"] or seat.get("status") == "closed":
            continue
        if ready and seat.get("id") == ready and seat.get("status") == expected:
            continue
        if seat.get("id") in failed and seat.get("status") in {"failed", "error"}:
            continue
        labels = direct._mapping(seat.get("labels"))
        require(
            labels.get("role") != role and seat.get("status") == "idle",
            "An existing seat needs reuse or reconciliation.",
        )


def _inspect(
    place: dict, attempt: dict, labels: dict, title: str, owner: str | None
) -> tuple[dict, list[dict]]:
    """Check full native identity, session labels and the timeline independently."""
    _workspace(place)
    seats = [
        s
        for s in _native(labels["operation"])
        if s.get("labels", {}).get("attempt") == labels["attempt"]
    ]
    require(
        len(seats) == 1,
        "Missing or ambiguous placement. Reconcile the existing intent.",
    )
    seat = seats[0]
    identity = direct._name(seat.get("id"))
    require(
        re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", identity),
        "Expected full native ID.",
    )
    require(
        seat.get("workspaceId") == place["workspace_id"]
        and all(seat["labels"].get(k) == v for k, v in labels.items())
        and attempt.get("agent_id", identity) == identity,
        "Native placement mismatch.",
    )
    info = direct._mapping(_paseo("inspect", identity))
    require(
        info.get("Id") == identity
        and info.get("Name") == title
        and info.get("Cwd") == place["cwd"]
        and info.get("Archived") is False
        and info.get("ParentAgentId") == owner,
        "Native session mismatch.",
    )
    ready = (
        info.get("PendingPermissions") == []
        and all(info.get(key.title()) == attempt[key] for key in ("provider", "model", "mode"))
        and info.get("Thinking") == attempt["effort"]
    )
    if "ready_id" not in attempt:
        require(ready, "Seat changed or permission pending.")
    info["placement_unchanged"] = ready
    timeline = direct._mapping(_paseo("logs", identity, "--tail", "1000"))
    require(
        timeline.get("agentId") == identity and isinstance(timeline.get("items"), list),
        "Missing correlated timeline.",
    )
    rows = [direct._mapping(row) for row in timeline["items"]]
    rows = [row for row in rows if row.get("type") != "reasoning"]
    if "unissued" in attempt:
        # Only the original ready exchange can authorize another preflight.
        # A replacement readiness refusal cannot justify launching another seat.
        require(
            info.get("Status") == "idle"
            and rows
            and attempt["unissued"] == {
                "ready_id": rows[0].get("messageId"),
                "history": guidance._hash(rows),
            },
            "Previously ready seat changed.",
        )
    return info, rows


def _probe(info: dict, rows: list[dict], check: str) -> str:
    """Only an exact failed, work-free readiness exchange may exclude an account."""
    require(
        len(rows) == 2
        and rows[0].get("type") == "user_message"
        and rows[0].get("text") == check
        and guidance._text(rows[0].get("messageId"))
        and rows[1].get("type") == "assistant_message",
        "Placement is not settled.",
    )
    reply = guidance._text(rows[1].get("text")).strip()
    if info.get("Status") == "idle" and reply == "READY":
        return "ready"
    if info.get("Status") == "error" and re.fullmatch(
        r"\[System Error\] (Insufficient Balance|Quota exceeded|Rate limit exceeded)"
        r"(?: \(request_id: [A-Za-z0-9_-]+\))?",
        reply,
        re.IGNORECASE,
    ):
        return "capacity"
    raise DispatchError("No verified capacity refusal. Reconcile this seat.")


def _pooled(attempt, policy, *, usage=True):
    # Native capability lists cannot attest exhaustion of a shared account
    # family. Retain its owner's fence until that evidence is available.
    for raw in direct._mapping(policy.get("domains", {})).values():
        domain = direct._mapping(raw)
        accounts = direct._names(domain.get("accounts", []))
        if attempt["account"] in accounts and (
            domain.get("provider") == "claude" or (usage and len(accounts) > 1)
        ):
            return True
    return attempt["provider"] == "claude"


def _utc(value: str) -> datetime:
    if not isinstance(value, str) or not value.endswith("+00:00"):
        raise DispatchError("Expected a UTC observation.")
    stamp = datetime.fromisoformat(value)
    require(stamp.isoformat() == value, "Invalid observation time.")
    return stamp


def _check_freshness(proof):
    observed = _utc(proof["observed_at"])
    require(
        _utc(proof["generation_at"]) <= observed
        and 0 <= (datetime.now(timezone.utc) - observed).total_seconds() <= direct.MAX_AGE,
        "Stale capacity evidence.",
    )


def _capacity(proof, expected: dict) -> dict:
    """Bind a collector observation to its route without retaining financial data."""
    proof = direct._mapping(proof)
    material = {"pool", "currency", "reserve", "source"}
    changing = {"proof_id", "generation", "previous_generation", "observed_at", "generation_at"}
    require(
        set(proof) == set(expected) | material | changing
        and all(type(v) is str for v in proof.values())
        and all(proof[k] == v for k, v in expected.items())
        and all(proof[k].strip() for k in material)
        and re.fullmatch(r"[A-Z]{3}", proof["currency"])
        and re.fullmatch(r"[0-9]+(?:\.[0-9]+)?(?:E[+-]?[0-9]+)?", proof["reserve"])
        and all(re.fullmatch(r"[0-9a-f]{32}", proof[k]) for k in ("proof_id", "generation"))
        and re.fullmatch(r"(?:[0-9a-f]{32})?", proof["previous_generation"])
        and len({proof["proof_id"], proof["generation"], proof["previous_generation"]}) == 3,
        "Invalid capacity evidence.",
    )
    _check_freshness(proof)
    return dict(
        scope=guidance._hash({k: proof[k] for k in set(proof) - changing}),
        **{k: proof[k] for k in changing},
    )


def _uplift(previous, fresh, attempts):
    """Only an increase first witnessed after this exact refusal can reopen it."""
    if fresh is None or not previous.get("refused_at"):
        return False
    old = previous["capacity_pin"]
    return (
        fresh["scope"] == old["scope"]
        and fresh["previous_generation"] == old["generation"]
        and _utc(old["observed_at"]) <= _utc(previous["refused_at"]) < _utc(fresh["generation_at"])
        and all(
            fresh["generation"] != a["capacity_pin"]["generation"]
            and fresh["proof_id"] != a["capacity_pin"]["proof_id"]
            for a in attempts
            if a["account"] == previous["account"]
        )
    )


def _same_capacity(pinned, fresh):
    """A read-only refresh can confirm a reserved generation, never replace it."""
    return fresh == pinned or (
        fresh is not None
        and all(
            fresh[k] == pinned[k]
            for k in ("scope", "generation", "generation_at", "previous_generation")
        )
        and fresh["proof_id"] != pinned["proof_id"]
        and _utc(fresh["observed_at"]) > _utc(pinned["observed_at"])
    )


def _effective(state):
    original = state["attempts"][-1]
    for step in reversed((state.get("recovery") or {}).get("attempts", [])):
        if "switch" in step:
            return {**original, **step["switch"]["target"]}
    return original


def _correlate(project, goal, state, rows, receipt, place, title):
    """Only our reserved continuation may explain another native work input."""
    resumes = (state.get("recovery") or {}).get("attempts", [])
    cursor = 3
    seen = {rows[0]["messageId"], rows[2]["messageId"]}
    for record in resumes:
        index = record["offset"]
        if index < cursor or len(rows) < index or guidance._hash(rows[:index]) != record["before"]:
            receipt.update(status="history_unconfirmed")
            return None
        switch = record.get("switch")
        resume = record.get("resume")
        if (
            ("switch" in record and not isinstance(switch, dict))
            or ("resume" in record and (switch is not None or not isinstance(resume, dict)))
            or str(record.get("nonce", "")).startswith("resume-") != ("resume" in record)
        ):
            receipt.update(status="history_unconfirmed")
            return None
        if switch is not None:
            if len(rows) <= index + 1:
                receipt.update(status="switch_unconfirmed")
                return None
            marker = rows[index]
            if (
                marker.get("type") != "provider_switch"
                or marker.get("fromProvider") != switch["source"]["provider"]
                or marker.get("toProvider") != switch["target"]["provider"]
                or marker.get("toModel") != switch["target"]["model"]
                or rows[index + 1].get("messageId") != switch["id"]
            ):
                receipt.update(status="later_input")
                return None
            index += 1
        if index == len(rows):
            receipt.update(status="resume_unconfirmed")
            return None
        item = rows[index]
        identity = item.get("messageId")
        if (
            item.get("type") != "user_message"
            or not isinstance(identity, str)
            or not identity.strip()
            or identity in seen
            or (resume is not None and resume.get("id") != identity)
            or _sha(guidance._text(item.get("text"))) != record["prompt_hash"]
            or record.get("accepted_id", identity) != identity
        ):
            receipt.update(status="later_input")
            return None
        if resume is not None:
            try:
                if (
                    not re.fullmatch(r"resume-[a-f0-9]{32}", record["nonce"])
                    or resume["prior_input"] != rows[cursor - 1]["messageId"]
                    or (record is resumes[-1] and resume["session"] != state["recovery"]["session"])
                ):
                    raise ValueError("Changed continuation session.")
                if "accepted_id" in record:
                    proof = direct._mapping(resume["admission"])
                    guidance._sha(proof["turn"])
                    if (
                        proof["session"] != guidance._sha(resume["session"])
                        or type(proof["first"]) is not int
                        or proof["first"] <= record["seq"]
                    ):
                        raise ValueError("Invalid continuation admission.")
                # Recheck the active segment even after an earlier observation
                # accepted it. An older segment has its own sealed admission.
                if record is resumes[-1]:
                    proof = continuation.native_resume(_effective(state), place, title, record)
                    if "accepted_id" in record and proof != resume["admission"]:
                        raise ValueError("Changed native turn.")
                    resume["admission"] = proof
            except (OSError, ValueError, KeyError, TypeError):
                receipt.update(status="resume_unconfirmed")
                return None
        if switch and "accepted_id" not in record:
            try:
                proof = continuation.native_switch(_effective(state), place, title, record, "proof")
            except (OSError, ValueError, KeyError, TypeError):
                receipt.update(status="switch_unconfirmed")
                return None
            switch["admission"] = proof
            state["recovery"]["session"] = proof["session"]
        if "accepted_id" not in record:
            require(
                state["phase"] == "resuming" and record is resumes[-1],
                "Invalid continuation reservation.",
            )
            record["accepted_id"] = identity
            _save(project, goal, state, "accepted")
            receipt.update(state)
        seen.add(identity)
        cursor = index + 1
    if any(row.get("type") == "user_message" for row in rows[cursor:]):
        receipt.update(status="later_input")
        return None
    return rows[cursor:]


def _remaining(place, attempt):
    until = min(place["expires_at"], attempt.get("send_expiry", place["expires_at"]))
    expiry = datetime.strptime(until, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    return int((expiry - datetime.now(timezone.utc)).total_seconds())


def _wait_turn(info, place, attempt):
    """Wait on the native turn only. No inference or scheduler registration."""
    seconds = min(10, _remaining(place, attempt))
    if seconds <= 0:
        return False
    start = time.monotonic()
    try:
        _paseo("wait", info["Id"], "--timeout", str(seconds))
    except direct.DirectRouteError:
        pass  # Recheck actual state even on a lost completion notification.
    if time.monotonic() - start < 0.2:
        time.sleep(0.2)
    return True


def _guard_work(place, attempt, info, rows, recovery, pool=None):
    if not info["placement_unchanged"]:
        raise DispatchError("Seat changed or permission pending.")
    anchor, work = continuation.snapshot(place)
    require(anchor == recovery["checkout"], "Checkout identity changed.")
    last_input = (
        recovery["attempts"][-1]["accepted_id"] if recovery["attempts"] else attempt["accepted_id"]
    )
    if pool:
        session, seq = continuation.session(
            place, attempt, info["Status"], rows[-2], last_input, pool
        )
    else:
        session, seq = continuation.session(place, attempt, info["Status"], rows[-1], last_input)
    require(
        session == recovery["session"] and seq > (recovery["attempts"] or [recovery])[-1]["seq"],
        "Session or queue changed.",
    )
    return work, seq


def _supervise(
    project,
    fields,
    place,
    state,
    labels,
    check,
    info,
    rows,
    enabled,
    renew,
    *,
    owner,
    single=False,
    authorize=lambda: None,
):
    """Follow the existing input and resume proven interruptions, never an unknown effect."""
    attempt = _effective(state)
    goal = fields["goal_id"]
    recovery = state.get("recovery")
    title = fields["brief"].splitlines()[0]
    pending_until = None
    rechecked = None
    while True:
        receipt = _observe(project, goal, state, info, rows, check, place, title)
        pool = None
        if (
            recovery
            and recovery.get("zerosub")
            and attempt["provider"] in _SWITCH_DESTINATIONS
            and receipt["status"] in ("accepted", "interrupted", "reply_observed")
        ):
            offset = next(
                i for i in reversed(range(len(rows))) if rows[i]["type"] == "user_message"
            )
            if any(
                row.get("type") == "plugin" and row.get("pluginId") == "zerosub"
                for row in rows[offset + 1 : -1]
            ):
                # A later message cannot settle an in-flight or uncertain pool operation.
                return {**receipt, "status": "held", "reason": "pool_changed"}
            if receipt["status"] == "reply_observed" and continuation.quota_notice(
                attempt["provider"], info["Status"], rows[-1]
            ):
                # A Claude limit can arrive as an idle reply before the plugin
                # has made its decision. Keep the watch alive for that decision.
                return {**receipt, "status": "pool_pending"}
            if (
                rows[-1].get("type") == "plugin"
                and rows[-1].get("pluginId") == "zerosub"
                and rows[-1].get("kind") == "zerosub-switch"
                and info["Status"] in ("idle", "error")
            ):
                pool = continuation.pool_hash(rows[-1])
                receipt.update(status="interrupted")
        if receipt["status"] == "reply_observed" and continuation.checkpoint(fields, rows[-1]):
            receipt.update(status="checkpoint")
        status = receipt["status"]
        if status == "reply_observed" and recovery and recovery["attempts"]:
            try:
                work, _ = _guard_work(place, attempt, info, rows, recovery)
                receipt["worktree_changed"] = work != recovery["attempts"][-1]["work"]
            except (OSError, ValueError):
                receipt.update(status="held", reason="continuation_readback")
        if not enabled:
            return receipt
        if (
            not single
            and status in {"accepted", "uncertain", "resume_unconfirmed", "switch_unconfirmed"}
            and info["placement_unchanged"]
            and info.get("Status") == "running"
            and _wait_turn(info, place, attempt)
        ):
            info, rows = _inspect(place, attempt, labels, title, owner)
            continue
        # Wait briefly for a late input or turn ID. No transport replay.
        if (
            not single
            and status in {"resume_unconfirmed", "switch_unconfirmed"}
            and info.get("PendingPermissions") == []
            and _remaining(place, attempt) > 0
        ):
            if pending_until is None:
                pending_until = time.monotonic() + _SWITCH_READBACK_SECONDS
            if time.monotonic() < pending_until:
                time.sleep(0.5)
                info, rows = _inspect(place, attempt, labels, title, owner)
                continue
        if (
            status not in ("interrupted", "checkpoint")
            or not recovery
            or _remaining(place, attempt) <= 0
        ):
            return receipt
        offset = next(i for i in reversed(range(len(rows))) if rows[i]["type"] == "user_message")
        reason = continuation.trigger(
            fields,
            info["Status"],
            rows[offset + 1 :],
            cwd=place["cwd"],
            pool=attempt["provider"] if pool else None,
        )
        if reason is None:
            return receipt
        switching = reason in _SWITCH_REASONS
        if switching and not recovery.get("switch_policy"):
            return receipt
        if reason == "provider_exit" and attempt["provider"] != "codex":
            return receipt
        previous = recovery["attempts"]
        try:
            before = guidance._hash(rows)
            work, seq = _guard_work(place, attempt, info, rows, recovery, pool)
            # A different failure or provider can require a different action
            # before the worker has a chance to write another byte.
            route_id = guidance._hash([attempt[k] for k in ("provider", "account", "model")])
            if any(
                r["work"] == work
                and r["reason"] == reason
                and r.get("route_id", route_id) == route_id
                for r in previous
            ) or (
                reason in ("checkpoint", "handoff")
                and (
                    work == recovery["initial"]
                    or any(
                        r["reason"] in ("checkpoint", "handoff") or r["work"] == work
                        for r in previous
                    )
                )
            ):
                return {**receipt, "status": "no_progress"}
            # A confirmed capacity failure can change provider only under the
            # original binding. Re-read ownership and history after resolution.
            message = rows[-2 if pool else -1]["text"]
            route, target, valid_until = renew(reason, message)
            failed = {a["agent_id"] for a in state["attempts"][:-1]}

            def recheck():
                require(
                    {s["id"] for s in _native(goal)} == failed | {attempt["agent_id"]},
                    "Ambiguous operation.",
                )
                _vacant(
                    place,
                    fields["role"],
                    failed,
                    ready=attempt["agent_id"],
                    expected=info["Status"],
                )
                latest, events = _inspect(place, attempt, labels, title, owner)
                require(
                    latest["Status"] == info["Status"]
                    and guidance._hash(events) == before
                    and _guard_work(place, attempt, latest, events, recovery, pool) == (work, seq),
                    "New evidence appeared. Reconcile again.",
                )

            recheck()
            route()
            require(_remaining(place, attempt) > 0, "Expired continuation.")
        except (ValueError, OSError):
            return {**receipt, "status": "held", "reason": "continuation_preflight"}
        # Distinguish new reservations from legacy records even if a field goes missing.
        nonce = ("" if switching else "resume-") + os.urandom(16).hex()
        message = continuation.instruction(receipt, nonce)
        record = dict(
            nonce=nonce,
            reason=reason,
            route_id=route_id,
            work=work,
            before=before,
            offset=len(rows),
            prompt_hash=_sha(message),
            seq=seq,
            trigger_hash=guidance._hash(rows[-1]),
        )
        until = min(place["expires_at"], attempt["send_expiry"], valid_until)
        deadline = datetime.strptime(until, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
        error = rows[-2 if pool else -1]["text"]
        transport = dict(
            id=str(uuid.uuid4()),
            prior_input=rows[offset]["messageId"],
            last=_sha(error),
            error=None
            if info["Status"] == "idle"
            else _sha(error.removeprefix("[System Error] ")),
            session=recovery["session"],
            expiry=int(deadline.timestamp() * 1000),
        )
        if switching:
            source = {k: attempt[k] for k in ("provider", "model", "mode", "effort", "account")}
            record["switch"] = dict(transport, source=source, target=target)
            if pool:
                record["switch"]["pool"] = pool
            try:
                record["switch"]["intent"] = continuation.native_switch(
                    attempt, place, title, record, "plan"
                )
            except (OSError, ValueError):
                # Planning is read-only. A transient local RPC failure must not
                # strand the foreground caller. Start again with a fresh native
                # observation and recheck every fence before reserving. A watcher
                # already gets its next observation on the following tick.
                if not single and rechecked != state["revision"] and _remaining(place, attempt) > 0:
                    rechecked = state["revision"]
                    authorize()
                    info, rows = _inspect(place, attempt, labels, title, owner)
                    continue
                return {**receipt, "status": "held", "reason": "native_switch_preflight"}
            except (TypeError, KeyError):
                return {**receipt, "status": "held", "reason": "native_switch_preflight"}
            try:
                require(
                    continuation.snapshot(place) == (recovery["checkout"], work), "Work changed."
                )
                route()
            except (OSError, TypeError, KeyError, ValueError):
                return {**receipt, "status": "held", "reason": "native_switch_preflight"}
        else:
            record["resume"] = transport
        # The slow, read-only checks must survive process death without making
        # an unsent proposal look like a lost transport acknowledgement.
        authorize()
        _save(project, goal, state, "checking")
        try:
            authorize()
            confirm_hold = route()
            recheck()
            authorize()
            require(_remaining(place, attempt) > 0, "Expired continuation.")
        except Exception:
            _save(project, goal, state, "accepted")
            raise
        # Persist the intent immediately before the effect. From this point
        # an interrupted call is ambiguous and may only be reconciled.
        reserved = False

        def reserve():
            nonlocal reserved
            require(
                not reserved and continuation.snapshot(place) == (recovery["checkout"], work),
                "Native continuation preconditions changed.",
            )
            confirm_hold()
            authorize()
            require(datetime.now(timezone.utc) < deadline, "Expired continuation.")
            previous.append(record)
            _save(project, goal, state, "resuming")
            reserved = True

        pending_until = None
        outcome = None
        try:
            if switching:
                reserve()
                continuation.native_switch(attempt, place, title, record, "switch")
            else:
                outcome = continuation.native_resume(attempt, place, title, record, reserve=reserve)
        except (OSError, ValueError, KeyError, TypeError):
            if not reserved:
                raise  # No issue permission was given. The next scan starts over.
            # Reconcile the original reservation even after transport failure.
        if outcome == {"withheld": True}:
            # The qualified client explicitly refused before invoking
            # transport. EOF, timeout or missing input never reach here.
            require(reserved and previous[-1] is record, "Unexpected native refusal.")
            previous.pop()
            _save(project, goal, state, "accepted")
            return {**state, "status": "held", "reason": "changed_before_send"}
        attempt = _effective(state)
        info, rows = _inspect(place, attempt, labels, title, owner)
        if single:
            enabled = False


def _observe(
    project: str,
    goal: str,
    state: dict,
    info: dict,
    rows: list[dict],
    check: str,
    place=None,
    title=None,
) -> dict:
    """Accepted is not completed. Never infer non-delivery from a missing callback."""
    attempt = state["attempts"][-1]
    sends = [item for item in rows if item.get("type") == "user_message"]
    receipt = {**state, "status": "uncertain"}
    if (
        len(sends) >= 2
        and len(rows) >= 3
        and rows[0] == sends[0]
        and rows[2] == sends[1]
        and rows[1].get("type") == "assistant_message"
        and guidance._text(rows[1].get("text")).strip() == "READY"
        and sends[0].get("text") == check
        and sends[0].get("messageId") == attempt["ready_id"]
        and _sha(guidance._text(sends[1].get("text"))) == attempt["prompt_hash"]
        and guidance._text(sends[1].get("messageId"))
        and sends[1]["messageId"] != attempt["ready_id"]
    ):
        message_id = sends[1]["messageId"]
        if "accepted_id" not in attempt:
            attempt["accepted_id"] = message_id
            _save(project, goal, state, "accepted")
        require(attempt["accepted_id"] == message_id, "Accepted message identity changed.")
        receipt.update(state, status="accepted", message_id=message_id)
        if not info["placement_unchanged"]:
            pending = state["phase"] == "resuming" and (state.get("recovery") or {}).get(
                "attempts", []
            )
            receipt.update(
                status="switch_unconfirmed" if pending and "switch" in pending[-1] else "held"
            )
        elif _correlate(project, goal, state, rows, receipt, place, title) is None:
            return receipt
        elif (
            info.get("Status") == "idle"
            and rows[-1].get("type") == "assistant_message"
            and not guidance._text(rows[-1].get("text")).startswith("[System Error] ")
        ):
            receipt.update(
                status="reply_observed",
                reply_hash=_sha(guidance._text(rows[-1].get("text"))),
            )
        elif info.get("Status") == "error":
            receipt.update(status="interrupted")
    elif "accepted_id" in attempt:
        receipt.update(status="history_unconfirmed", message_id=attempt["accepted_id"])
    return receipt


def _send(agent: str, prompt: str) -> None:
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "prompt"
        path.write_text(prompt, encoding="utf-8")
        _paseo(
            "send",
            agent,
            "--behavior",
            "queue",
            "--no-wait",
            "--prompt-file",
            str(path),
        )


def _start(path: Path, place: dict, attempt: dict, labels: dict, title: str, check: str) -> None:
    command = [
        "run",
        "--title",
        title,
        "--workspace",
        place["workspace_id"],
        "--cwd",
        place["cwd"],
        "--provider",
        attempt["provider"] + "/" + attempt["model"],
        "--mode",
        attempt["mode"],
        "--env",
        "KONTOR_CONFIG_DIR=" + str(path),
        "--no-wait",
    ]
    if attempt["effort"]:
        command += ["--thinking", attempt["effort"]]
    for k, v in labels.items():
        command += ["--label", k + "=" + v]
    try:
        launch = direct._mapping(_paseo(*command, check))
        attempt["agent_id"] = direct._name(launch["agentId"])
    except direct.DirectRouteError:
        return  # Inspect by reserved label. Never issue a second launch.
    try:
        _paseo("wait", attempt["agent_id"], "--timeout", "12")
    except direct.DirectRouteError:
        pass  # A failed turn may return a nonzero exit. Read its actual status.


def _policy(path: Path, binding: str, role: str) -> dict:
    config = direct._reference(path, "orchestration/tooling.yml")
    try:
        doc = direct._mapping(direct.yaml.load(config.read_bytes(), Loader=direct._UniqueKeyLoader))
        settings = direct._mapping(doc.get("direct_delivery"))
        require(
            binding.startswith("team/")
            and direct._mapping(settings.get("roles")).get(binding) == role,
            "This team slot is not enabled for direct delivery.",
        )
        for key in ("watch_bindings", "native_switch_bindings", "zerosub_exhaustion_bindings"):
            allowed = settings.get(key, [])
            require(
                isinstance(allowed, list)
                and all(isinstance(name, str) and name in settings["roles"] for name in allowed),
                "Unknown direct recovery binding.",
            )
        require(
            set(settings.get("zerosub_exhaustion_bindings", []))
            <= set(settings.get("native_switch_bindings", [])),
            "Pool recovery requires native switching.",
        )
        direct._mapping(settings.get("modes"))
        return settings
    except direct.yaml.YAMLError:
        raise DispatchError("Invalid direct delivery settings.") from None


def dispatch(
    path,
    host,
    binding,
    assignment,
    placement,
    unavailable,
    excluded,
    check_handoff,
    *,
    observe=False,
    supervise=False,
    watch_grant=None,
    require_watch=False,
    latest_capacity=None,
    route_held=None,
):
    args = (path, host, binding, assignment, placement, unavailable, excluded, check_handoff)
    observers = dict(latest_capacity=latest_capacity, route_held=route_held)
    if not supervise or observe:
        require(not require_watch or observe, "Watcher enrollment requires supervision.")
        return _dispatch(*args, observe=observe, supervise=supervise, **observers)
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    policy = _policy(path, binding, fields["role"])
    if binding not in policy.get("watch_bindings", []):
        require(not require_watch, "Binding is not enabled for watcher enrollment.")
        return _dispatch(*args, supervise=True, **observers)
    project = guidance._config(path)[0]
    goal = fields["goal_id"]
    registration = watch_grant or supervision.registration
    request = dict(
        goal_id=goal,
        config=str(path),
        host=str(host.absolute()),
        assignment=str(assignment.absolute()),
        placement=str(placement.absolute()),
        binding=binding,
        unavailable=list(unavailable),
        excluded=list(excluded),
    )
    # A foreground owner can work without delegating its authority. A parent
    # that cannot be positively identified never enrolls a child.
    parent = os.environ.get("PASEO_AGENT_ID")
    grant = registration(path, binding)
    if grant:
        request["grant"] = grant
        if parent:
            try:
                request.update(parent=parent, parent_proof=supervision.parent_identity(parent))
            except (ValueError, OSError):
                grant = None
    require(not require_watch or grant, "Missing watcher grant or verified parent.")

    def eligible():
        return grant and registration(path, binding) == grant

    with supervision.owner(project, goal) as acquired:
        require(acquired, "This assignment already has a supervisor.")
        try:
            receipt = _dispatch(
                *args,
                supervise=True,
                watch=request if grant else None,
                eligible=eligible,
                require_watch=require_watch,
                **observers,
            )
        except KeyboardInterrupt:
            supervision.retire(project, goal)
            raise
        if receipt["status"] in (
            "reply_observed",
            "later_input",
            "no_progress",
        ):
            supervision.retire(project, goal)
        elif require_watch:
            # Native acceptance alone does not establish ongoing supervision.
            require(eligible(), "Watch authorization changed.")
            with guidance._history(project, wait=False) as db:
                _check_watch(db, goal, request)
        return receipt


def _check_watch(db, goal, watch):
    require(
        db.execute(
            "SELECT 1 FROM supervised WHERE goal=? AND request=?",
            (goal, json.dumps(watch)),
        ).fetchone(),
        "Watch registration changed.",
    )


def _dispatch(
    path: Path,
    host: Path,
    binding: str,
    assignment: Path,
    placement: Path,
    unavailable: tuple[str, ...],
    excluded: tuple[str, ...],
    check_handoff,
    *,
    observe: bool = False,
    supervise: bool = False,
    watch=None,
    orphan=None,
    authorize=lambda: None,
    eligible=lambda: False,
    require_watch=False,
    latest_capacity=None,
    route_held=None,
) -> dict:
    """Deliver one assignment or reconcile the original native turn."""
    supervise = supervise and not observe
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    declared = guidance._fields(
        placement,
        {"project_id", "workspace_id", "cwd", "commit", "epic", "task", "expires_at"},
    )
    place = declared
    goal, role = fields["goal_id"], fields["role"]
    for token in (
        role,
        place["epic"],
        place["task"],
        place["workspace_id"],
        place["project_id"],
    ):
        direct._name(token)
    require(
        re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}", goal),
        "Invalid operation ID.",
    )
    title = fields["brief"].splitlines()[0]
    require(
        fields["risk"] == "routine"
        and title.startswith(f"{role} • {place['task']} • ")
        and len(title) <= 160,
        "Require a routine assignment with an exact role and task title.",
    )
    check = (
        title + "\nPlacement check only. No tools or task effects. Reply READY and end this turn."
    )
    project, _ = guidance._config(path)
    settings = _policy(path, binding, role)
    modes = settings["modes"]
    if "paseo_project" in settings:
        native = direct._mapping(settings["paseo_project"])
        name = native.get("name")
        require(
            set(native) == {"id", "name"}
            and native["id"] == place["project_id"]
            and isinstance(name, str)
            and bool(name.strip())
            and name == name.strip()
            and name.isprintable(),
            "Placement must match the configured Paseo project.",
        )
        # Included in the reserved scope, then rechecked against native inventory.
        place = dict(declared, project_name=name)
    if watch:
        require(
            watch.get("goal_id") == goal and binding in settings.get("watch_bindings", []),
            "Watch scope changed.",
        )
    _, entry, policy, host_data = direct._sources(path, host)
    try:
        definition = direct._mapping(direct.yaml.load(policy, Loader=direct._UniqueKeyLoader))
    except direct.yaml.YAMLError:
        raise DispatchError("Invalid fleet policy.") from None
    rules = direct._mapping(definition.get("rules", {}))
    if binding in direct._mapping(rules.get("independent_of", {})):
        require(
            direct._names(excluded),
            "Exclude all contributor vendors for independent work.",
        )
    policy_hash = hashlib.sha256(policy).hexdigest()
    host_hash = hashlib.sha256(host_data).hexdigest()
    owner = os.environ.get("PASEO_AGENT_ID")
    if orphan is not None:
        require(watch and orphan == goal and not owner, "Invalid watcher owner.")
        owner = watch.get("parent")

    def check_inputs():
        require(
            _policy(path, binding, role) == settings
            and direct._sources(path, host)[1:] == (entry, policy, host_data)
            and guidance._fields(assignment, guidance._ASSIGNMENT) == fields
            and guidance._fields(placement, set(declared)) == declared
            and os.environ.get("PASEO_AGENT_ID") == (None if orphan is not None else owner),
            "Original assignment changed.",
        )

    def guard():
        if watch and owner:
            require(
                owner == watch.get("parent")
                and supervision.parent_identity(owner) == watch.get("parent_proof"),
                "Original parent changed.",
            )
        authorize()
        if require_watch or orphan is not None:
            if require_watch:
                require(eligible(), "Watch authorization changed.")
            if state.get("phase") in ("sending", "accepted", "checking", "resuming"):
                with guidance._history(project, wait=False) as db:
                    _check_watch(db, goal, watch)
        if state.get("phase") == "checking":
            check_inputs()

    scope_fields = [
        fields,
        place,
        owner,
        binding,
        str(path),
        modes,
        policy_hash,
        host_hash,
        hashlib.sha256(entry).hexdigest(),
        sorted(unavailable),
        sorted(excluded),
    ]
    state = _read_state(project, goal)
    # Older readers cannot honor required enrollment. Make them refuse this
    # scope even on rollback while a readiness probe is still outstanding.
    if state.get("watch_required") or (not state["revision"] and require_watch):
        scope_fields.append("kontor/required-watch@1")
        state["watch_required"] = True
    if state.get("phase") == "resuming":
        pending = (state.get("recovery") or {}).get("attempts")
        require(
            isinstance(pending, list)
            and bool(pending)
            and isinstance(pending[-1], dict)
            and "accepted_id" not in pending[-1],
            "Missing continuation reservation.",
        )
    if orphan is not None:
        guard()
        require(
            state.get("phase") in ("sending", "accepted", "checking", "resuming")
            and (state.get("recovery") or {}).get("watch") == guidance._hash(watch),
            "No orphaned work.",
        )
    if state.get("route_hold_required"):
        scope_fields.append("route_hold_v1")
        require(observe or callable(route_held), "No route hold observer for this assignment.")
    # Previously captured pins retain their original expiry. New admissions
    # can renew the UTC window only, with the same owner and exact work.
    if state.get("scope") != guidance._hash(scope_fields):
        scope_fields[1] = {k: v for k, v in place.items() if k != "expires_at"}
    scope = guidance._hash(scope_fields)
    require(
        state.setdefault("scope", scope) == scope,
        "Use the original assignment, owner and pin.",
    )
    if (
        not observe
        and callable(route_held)
        and not state.get("route_hold_required")
        and state.get("phase") in (None, "placing", "capacity")
    ):
        # Bind the veto when reserving new work. Older readers cannot match
        # this scope and issue a retained ready seat without its project hold.
        state["route_hold_required"] = True
        state["scope"] = guidance._hash([*scope_fields, "route_hold_v1"])
    if not state["revision"] and supervise:
        # Bind the upper bound at original placement, including retries that
        # later return from a readiness probe or capacity refusal.
        if watch:
            state["watch_intent"] = guidance._hash(watch)
        if binding in settings.get("native_switch_bindings", []):
            state["switch_intent"] = guidance._hash(settings)
    # Keep an explicit delegation requirement across retries of an unsent seat.
    if require_watch:
        require(
            watch and state.get("watch_intent") == guidance._hash(watch),
            "Use the original watcher enrollment.",
        )
        if state.get("phase") in ("sending", "accepted", "checking", "resuming"):
            require(
                (state.get("recovery") or {}).get("watch") == state["watch_intent"],
                "Original watch enrollment missing.",
            )
    elif state.get("watch_required") and not observe and orphan is None:
        raise DispatchError("Repeat dispatch with the original watcher.")
    slot = guidance._hash([place["project_id"], place["workspace_id"]])
    require(state.setdefault("slot", slot) == slot, "Checkout reservation changed.")
    attempts = state["attempts"]
    labels = dict(
        epic=place["epic"],
        task=place["task"],
        role=role,
        orchestration="paseo-direct",
        operation=goal,
        fleet=policy_hash,
    )

    def check_refusal(attempt):
        # A bare alias can represent a whole managed family, even when
        # only one account name is mapped in the project's fleet.
        require(
            not _pooled(attempt, definition)
            and not (
                attempt["provider"] in _SWITCH_DESTINATIONS
                and binding in settings.get("zerosub_exhaustion_bindings", [])
            ),
            "Account pool exhaustion unproven.",
        )

    def route_fields(route):
        doc = direct._mapping(direct.yaml.load(host_data, Loader=direct._UniqueKeyLoader))
        account = route["account"]
        source = direct._mapping(direct._mapping(doc["provider_accounts"])[account])
        require(source.get("native_alias") == route["provider"], "Native alias changed.")
        return dict(
            account=account, provider=direct._name(source["provider"]), model_id=route["model"]
        )

    def check_hold(route):
        """Reconfirm the veto after native reads without a second catalog lookup."""
        if route_held is None:
            return lambda: None
        fields = route_fields(route)

        def verify():
            require(
                route_held(config_dir=path, **fields) is False,
                "Selected route is on hold.",
            )

        revision = getattr(route_held, "revision", None)
        if revision is None:
            verify()
            return verify

        def sample():
            require(callable(revision), "Missing route hold observer.")
            value = revision()
            require(
                type(value) is str and re.fullmatch(r"[0-9a-f]{64}", value),
                "Invalid route hold revision.",
            )
            return value

        # Capture before the veto, never after it. A change during either
        # observation invalidates the proposal, even if the route was clear.
        before = sample()
        verify()

        def confirm():
            require(sample() == before, "Route hold state changed.")

        return confirm

    def balance(route):
        if (
            not callable(latest_capacity)
            or not callable(route_held)
            or route["provider"] in _SWITCH_DESTINATIONS
        ):
            return None
        identity = route_fields(route)
        value = latest_capacity(config_dir=path, **identity)
        if value is None:
            return None
        root = direct._mapping(direct.yaml.load(entry, Loader=direct._UniqueKeyLoader))
        proof = _capacity(
            value,
            dict(
                **identity,
                native_alias=route["provider"],
                scope="provider_singleton",
                project=direct._name(direct._mapping(root["project"])["key"]),
                host_hash=host_hash,
                policy_hash=policy_hash,
            ),
        )
        proof["scope"] = guidance._hash([proof["scope"], settings, watch])
        return proof

    def refusal_session(attempt, rows):
        # The CLI view alone cannot establish that the native queue is empty.
        return guidance._hash(
            continuation.session(place, attempt, "error", rows[1], rows[0]["messageId"])
        )

    def refuse(attempt, info, rows):
        check_refusal(attempt)
        attempt.update(
            agent_id=info["Id"],
            refusal_id=rows[0]["messageId"],
            refusal_hash=guidance._hash(rows),
        )
        if "capacity_pin" in attempt and re.match(
            r"^\[System Error\] Insufficient Balance(?: |$)", rows[1]["text"].strip(), re.I
        ):
            try:
                session = refusal_session(attempt, rows)
            except (OSError, ValueError, TypeError, KeyError):
                pass  # No baseline for reentry. Keep the original exclusion.
            else:
                attempt.update(
                    refused_at=datetime.now(timezone.utc).isoformat(), refusal_session=session
                )
        _save(project, goal, state, "capacity")

    def reconcile(prior, ready=None):
        """A late effect on any refused seat cancels the entire new proposal."""
        ids = {a["agent_id"] for a in prior}
        seats = _native(goal)
        expected = ids | ({ready} if ready else set())
        require(
            len(ids) == len(prior)
            and len(expected) == len(seats)
            and {s.get("id") for s in seats} == expected,
            "Existing operation needs reconciliation.",
        )
        for old in prior:
            check_refusal(old)
            tags = dict(labels, attempt=old["nonce"], guidance=old["level"])
            seat, events = _inspect(place, old, tags, title, owner)
            require(
                "ready_id" not in old
                and "accepted_id" not in old
                and "send_expiry" not in old
                and _probe(seat, events, check) == "capacity"
                and old.get("refusal_id") == events[0]["messageId"]
                and old.get("refusal_hash") == guidance._hash(events)
                and (
                    "refused_at" not in old
                    or old.get("refusal_session") == refusal_session(old, events)
                ),
                "Prior refusal changed or cannot be verified.",
            )
        _checkout(place)
        _vacant(place, role, ids, ready=ready)

    def before_effect(route, current, prior, ready=None, enrolled=None):
        # Run slow project callbacks before the final native and ownership
        # reads. They may yield while the session or reservation changes.
        proof = None
        check_handoff(path, host, route)
        confirm_hold = check_hold(route)
        if current.get("restored") or ("capacity_pin" in current and not ready):
            proof = balance(route)
            require(
                _same_capacity(current["capacity_pin"], proof),
                "Capacity evidence changed.",
            )
        if enrolled:
            guard()
            if not require_watch:
                require(eligible(), "Watch authorization changed.")
        reconcile(prior, ready)
        if ready:
            seat, events = _inspect(place, current, labels, title, owner)
            require(
                seat["placement_unchanged"]
                and _probe(seat, events, check) == "ready"
                and events[0]["messageId"] == current["ready_id"]
                and guidance._hash(events) == readiness["history"],
                "Readiness or placement changed before work input.",
            )
        confirm_hold()
        guard()
        if enrolled and not require_watch:
            require(eligible(), "Watch authorization changed.")
        check_inputs()
        with guidance._history(project, wait=False) as db:
            if enrolled:
                _check_watch(db, goal, watch)
            require(
                db.execute(
                    """SELECT 1 FROM dispatch JOIN slots USING(goal)
                       WHERE goal=? AND slot=? AND revision=? AND body=? AND NOT EXISTS
                       (SELECT 1 FROM pins JOIN results USING(assignment_id) WHERE goal_id=?)""",
                    (goal, slot, state["revision"], json.dumps(state, sort_keys=True), goal),
                ).fetchone(),
                "Assignment settled or reservation changed.",
            )
        if proof is not None:
            _check_freshness(proof)
        _deadline({"expires_at": route["receipt"]["body"]["selected_validity"]["valid_until"]})
        _deadline(place)

    def renew(reason, message):
        switching = reason in _SWITCH_REASONS
        active = _effective(state)
        rejected = set(failed)
        if attempts[-1].get("restored"):
            rejected.discard(attempts[-1]["account"])
        rejected.update(unavailable)
        recovery = state["recovery"]
        for step in recovery["attempts"]:
            if "switch" in step:
                rejected.add(step["switch"]["source"]["account"])
        if switching:
            require(
                recovery.get("switch_policy") == guidance._hash(settings)
                and binding in settings.get("native_switch_bindings", []),
                "This placement cannot move between providers.",
            )
            rejected.add(active["account"])
            host_doc = direct._mapping(direct.yaml.load(host_data, Loader=direct._UniqueKeyLoader))
            accounts = direct._mapping(host_doc.get("provider_accounts", {}))
            # trigger() has already verified the exact source error. A provider
            # outage affects the whole alias, a retired model need not.
            outage = message.casefold().startswith("[system error] provider unavailable")
            retired = message.casefold().startswith("[system error] model retired")
            if reason == "pool_exhausted":
                require(
                    recovery.get("zerosub")
                    and binding in settings.get("zerosub_exhaustion_bindings", []),
                    "No original pool recovery binding.",
                )
            elif reason == "capacity":
                require(
                    not _pooled(active, definition, usage=not (outage or retired))
                    and not (
                        recovery.get("zerosub")
                        and active["provider"] in _SWITCH_DESTINATIONS
                        and not (outage or retired)
                    ),
                    "Account pool exhaustion unproven.",
                )
            for key, value in accounts.items():
                alias = direct._mapping(value).get("native_alias")
                if alias == active["provider"]:
                    # An explicit transfer requests another provider. A usage
                    # failure cannot bypass a better-ranked eligible account.
                    if reason in ("handoff", "pool_exhausted") or outage:
                        rejected.add(key)
                elif alias not in _SWITCH_DESTINATIONS:
                    rejected.add(key)
        route = direct.resolve_direct(
            path,
            host,
            binding,
            unavailable_accounts=tuple(sorted(rejected)),
            excluded_vendors=excluded,
            route_held=route_held,
        )
        require(
            route["policy_hash"] == policy_hash
            and route["host_hash"] == host_hash
            and route["account"] not in rejected
            and (
                switching
                or all(route[k] == active[k] for k in ("account", "model", "effort", "provider"))
            ),
            "Original route is unavailable.",
        )

        def check_route():
            check_handoff(path, host, route)
            confirm_hold = check_hold(route)
            check_inputs()
            return confirm_hold

        target = None
        if switching:
            mode = modes.get(route["provider"])
            require(
                route["provider"] in _SWITCH_DESTINATIONS
                and route["provider"] != active["provider"]
                and mode in {"auto", "auto-review", "build", "default"},
                "No eligible alternative provider.",
            )
            target = {k: route[k] for k in ("account", "provider", "model", "effort")}
            target["mode"] = mode
        return check_route, target, route["receipt"]["body"]["selected_validity"]["valid_until"]

    while True:
        failed = tuple(dict.fromkeys(a["account"] for a in attempts if a.get("refusal_id")))
        placing = state.get("phase") in (None, "capacity")
        if observe and state.get("phase") == "capacity":
            return {**state, "status": "capacity"}
        if placing:
            require(not observe, "No pending effect to observe.")
            _deadline(place)
            reconcile(attempts)
        else:
            attempt = _effective(state)
            labels.update(attempt=attempt["nonce"], guidance=attempt["level"])
            info, rows = _inspect(place, attempt, labels, title, owner)
            if state["phase"] in ("sending", "accepted", "checking", "resuming"):
                return _supervise(
                    project,
                    fields,
                    place,
                    state,
                    labels,
                    check,
                    info,
                    rows,
                    supervise,
                    renew,
                    single=orphan is not None,
                    owner=owner,
                    authorize=guard,
                )
            while (
                supervise and info.get("Status") == "running" and _wait_turn(info, place, attempt)
            ):
                info, rows = _inspect(place, attempt, labels, title, owner)
            status = _probe(info, rows, check)
            if observe:
                return {**state, "status": status}
            if status == "capacity":
                refuse(attempt, info, rows)
                continue
        _deadline(place)
        prior = attempts[:] if placing else attempts[:-1]
        reopened = {}
        for account, refusal in {a["account"]: a for a in prior}.items():
            if account in unavailable or not refusal.get("refused_at"):
                continue
            fresh_pin = balance(refusal)
            if _uplift(refusal, fresh_pin, prior):
                reopened[account] = (refusal["provider"], refusal["model"], fresh_pin)
        blocked = tuple(k for k in failed if k not in reopened)

        def veto(*, config_dir, account, provider, model_id):
            if account in reopened and reopened[account][1] != model_id:
                return True
            return route_held is not None and route_held(
                config_dir=config_dir, account=account, provider=provider, model_id=model_id
            ) is not False

        route = direct.resolve_direct(
            path,
            host,
            binding,
            unavailable_accounts=unavailable + blocked,
            excluded_vendors=excluded,
            route_held=veto,
        )
        require(
            route["policy_hash"] == policy_hash
            and route["host_hash"] == host_hash
            and route["account"] not in unavailable + blocked,
            "Fleet or host changed. Reconcile this pin.",
        )
        mode = modes.get(route["provider"])
        require(
            mode in {"auto", "auto-review", "build", "default"},
            "No eligible native permission mode for this provider.",
        )
        guide = guidance.prepare(path, route, assignment)
        require(
            guide["goal_id"] == goal
            and guide["prompt"].startswith(fields["brief"] + "\n\n")
            and guidance._fields(assignment, guidance._ASSIGNMENT) == fields,
            "Assignment changed during preparation.",
        )
        pin = {key: route[key] for key in ("account", "provider", "model", "effort")}
        pin.update(
            mode=mode,
            **{k: guide[k] for k in ("assignment_id", "prompt_hash", "level")},
        )
        if route["account"] in reopened:
            alias, model, proof = reopened[route["account"]]
            require((route["provider"], route["model"]) == (alias, model), "Different capacity route.")
            if not placing:
                require(
                    attempts[-1].get("restored") is True
                    and _same_capacity(attempts[-1]["capacity_pin"], proof),
                    "Capacity generation changed.",
                )
                attempts[-1]["capacity_pin"] = proof
            pin.update(restored=True, capacity_pin=proof)
        if placing:
            attempt = dict(pin, nonce=os.urandom(16).hex())
            if "capacity_pin" not in attempt:
                baseline = balance(route)
                if baseline:
                    attempt["capacity_pin"] = baseline
            attempts.append(attempt)
        else:
            attempt = attempts[-1]
            require(
                attempt.get("restored") == pin.get("restored")
                and all(attempt[key] == value for key, value in pin.items()),
                "A reserved placement changed. Reconcile its native identity.",
            )
        labels.update(attempt=attempt["nonce"], guidance=attempt["level"])
        if placing:
            check_handoff(path, host, route)
            if require_watch:
                guard()
            require(_policy(path, binding, role) == settings, "Permission settings changed.")
            _deadline(place)
            attempt["placement_expiry"] = place["expires_at"]
            _save(project, goal, state, "placing")
            try:
                before_effect(route, attempt, prior)
            except Exception:
                # This proposal demonstrably never reached the native client.
                # A process loss or any later failure leaves the reservation intact.
                attempts.pop()
                _save(project, goal, state, "capacity")
                raise
            _start(path, place, attempt, labels, title, check)
        info, rows = _inspect(place, attempt, labels, title, owner)
        while supervise and info.get("Status") == "running" and _wait_turn(info, place, attempt):
            info, rows = _inspect(place, attempt, labels, title, owner)
        outcome = _probe(info, rows, check)
        attempt["agent_id"] = info["Id"]
        if outcome == "capacity":
            refuse(attempt, info, rows)
            continue
        _checkout(place)
        _vacant(place, role, {a["agent_id"] for a in attempts[:-1]}, ready=info["Id"])
        # Readiness may span a route validity window. Renew the same route,
        # never silently transfer a reservation to a different account.
        fresh = direct.resolve_direct(
            path,
            host,
            binding,
            unavailable_accounts=unavailable + blocked,
            excluded_vendors=excluded,
            route_held=veto,
        )
        for key in (
            "account",
            "provider",
            "model",
            "effort",
            "policy_hash",
            "host_hash",
        ):
            require(route[key] == fresh[key], "Placement changed before delivery.")
        check_handoff(path, host, fresh)
        require(_policy(path, binding, role) == settings, "Permission settings changed.")
        _deadline(place)
        attempt["send_expiry"] = place["expires_at"]
        attempt["ready_id"] = rows[0]["messageId"]
        readiness = dict(ready_id=attempt["ready_id"], history=guidance._hash(rows))
        attempt.pop("unissued", None)
        if supervise:
            state["recovery"] = continuation.enroll(place, attempt, rows[-1])
            if state["recovery"]:
                if watch and state.get("watch_intent") == guidance._hash(watch) and eligible():
                    guard()
                    state["recovery"]["watch"] = state["watch_intent"]
                if state.get("switch_intent") == guidance._hash(settings):
                    state["recovery"]["switch_policy"] = state["switch_intent"]
                    if binding in settings.get("zerosub_exhaustion_bindings", []):
                        state["recovery"]["zerosub"] = True
            require(_policy(path, binding, role) == settings, "Delivery settings changed.")
            check_handoff(path, host, fresh)
            _deadline(place)
        enrolled = (state.get("recovery") or {}).get("watch")
        if not require_watch or enrolled:
            _save(project, goal, state, "sending", watch=watch if enrolled else None)
        try:
            require(not require_watch or enrolled, "Cannot enroll this seat for recovery.")
            before_effect(fresh, attempt, prior, info["Id"], enrolled)
        except Exception:
            # The ready seat exists but the work input was never issued.
            # Keep that same reservation and let the next caller recheck it.
            state.pop("recovery", None)
            attempt.pop("send_expiry")
            attempt.pop("ready_id")
            attempt["unissued"] = readiness
            _save(project, goal, state, "placing", watch=watch if enrolled else None)
            raise
        try:
            _send(info["Id"], guide["prompt"])
        except direct.DirectRouteError:
            pass  # The send may already have reached this agent.
        info, rows = _inspect(place, attempt, labels, title, owner)
        return _supervise(
            project,
            fields,
            place,
            state,
            labels,
            check,
            info,
            rows,
            supervise,
            renew,
            owner=owner,
            authorize=guard,
        )

"""Trusted operator disposition for one parked standalone supervised writer.

A standalone Tickets desk assignment has no epic or delivery record. The
operator publishes one private, immutable, narrowly scoped decision before the
lead can issue the next supervised correction beyond the ordinary limit.
Activation, dispatch and preflight recheck the record against the original
ledger, checkout and current authority; workers and leads never publish it.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
import stat
import tempfile
from contextlib import closing, nullcontext
from datetime import datetime, timezone
from pathlib import Path

from . import delivery, direct, guidance, reconciliation, supervision, verified_qa

SCHEMA = "kontor/standalone-recovery@1"
_DECISION_KEYS = {
    "prior_authorizations",
    "authorization",
    "approach",
    "verification_plan",
    "expires_at",
}
_ROUTE_KEYS = ("account", "provider", "model", "effort", "mode")
_COMMIT = re.compile(r"[0-9a-f]{40}")
_STAMP = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z")
_RECORD_KEYS = {
    "prior_authorizations",
    "assignment_sha256",
    "grant_sha256",
    "schema",
    "project",
    "project_id",
    "workspace_id",
    "task",
    "ticket_topic",
    "cwd",
    "goal_id",
    "intent_id",
    "intent_sha256",
    "owner",
    "worker",
    "role",
    "operation",
    "risk",
    "binding_key",
    "policy_hash",
    "route",
    "baseline",
    "rejected_commit",
    "failed_goal_id",
    "failed_assignment_id",
    "evidence",
    "round",
    "rejection_history",
    "history_sha256",
    "original_expires_at",
    "remaining_budget",
    "placement_expires_at",
    "expires_at",
    "authorization",
    "approach",
    "strategy_sha256",
    "verification_plan",
}


def is_standalone(place: dict) -> bool:
    """A Tickets desk place has a ticket topic and no epic or delivery ID."""
    return (
        isinstance(place, dict)
        and "ticket_topic" in place
        and "epic" not in place
        and "delivery_id" not in place
    )


def identity(project: str, failed_assignment_id: str) -> str:
    return guidance._hash([SCHEMA, project, failed_assignment_id])


def _intent_digest(intent: dict) -> str:
    """Bind the correction without machine-local evidence locators."""
    value = {key: item for key, item in intent.items() if key != "evidence_path"}
    history = value.get("rejection_history")
    if isinstance(history, list):
        value["rejection_history"] = [
            {key: item for key, item in entry.items() if key != "evidence_path"}
            if isinstance(entry, dict)
            else entry
            for entry in history
        ]
    return guidance._hash(value)


def _path(project: str, failed_assignment_id: str, *, create: bool = False) -> Path:
    folder = _folder(create=create)
    return folder / ("standalone-" + identity(project, failed_assignment_id) + ".json")


def _folder(*, create: bool = False) -> Path:
    root = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    if not root.is_absolute() or (root / "kontor").is_symlink():
        raise delivery.Hold("missing_authority", "Verify the private state directory.")
    folder = root / "kontor/delivery"
    if create:
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        (root / "kontor").mkdir(mode=0o700, exist_ok=True)
        folder.mkdir(mode=0o700, exist_ok=True)
    if folder.exists() or folder.is_symlink():
        info = folder.lstat()
        if (
            not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o077
        ):
            raise delivery.Hold(
                "standalone_disposition_invalid",
                "Verify the private delivery directory.",
            )
    return folder


def _require(
    ok: object,
    reason: str,
    action: str = "Verify the original standalone writer and trusted decision.",
) -> None:
    if not ok:
        raise delivery.Hold(reason, action)


def _deadline(value: object, reason: str):
    _require(
        isinstance(value, str) and bool(_STAMP.fullmatch(value)),
        reason,
        "Use an exact UTC timestamp.",
    )
    try:
        return datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ").replace(
            tzinfo=timezone.utc
        )
    except ValueError:
        raise delivery.Hold(reason, "Use an exact UTC timestamp.") from None


def _text(
    value: object,
    reason: str = "standalone_disposition_invalid",
    *,
    multiline: bool = False,
) -> str:
    _require(
        isinstance(value, str) and bool(value.strip()),
        reason,
        "Expected a nonempty text field.",
    )
    limit = 16 * 1024 if multiline else 8 * 1024
    _require(len(value) <= limit, reason, "The decision text is too long.")
    if multiline:
        _require(
            all(
                character.isprintable() or character in "\n\r\t" for character in value
            ),
            reason,
            "The decision text contains control characters.",
        )
    else:
        _require(
            value.isprintable(),
            reason,
            "The decision text contains control characters.",
        )
    return value


def _sha(value: object, reason: str = "standalone_disposition_invalid") -> str:
    _require(
        isinstance(value, str) and bool(re.fullmatch(r"[0-9a-f]{64}", value)),
        reason,
        "Expected a SHA-256 digest.",
    )
    return value


def _commit(value: object, reason: str = "standalone_disposition_invalid") -> str:
    _require(
        isinstance(value, str) and bool(_COMMIT.fullmatch(value)),
        reason,
        "Expected an exact commit.",
    )
    return value


def _normalized(text: str) -> str:
    return " ".join(text.casefold().split())


def _strategy(approach: str) -> str:
    return guidance._hash(_normalized(approach))


def _validate_shape(record: object) -> dict:
    from . import dispatch

    reason = "standalone_disposition_invalid"
    _require(
        isinstance(record, dict) and set(record) == _RECORD_KEYS,
        reason,
        "Unexpected or missing disposition fields.",
    )
    _require(record["schema"] == SCHEMA, reason, "Unknown disposition schema.")
    for key in (
        "project",
        "project_id",
        "workspace_id",
        "task",
        "ticket_topic",
        "cwd",
        "goal_id",
        "intent_id",
        "owner",
        "worker",
        "role",
        "operation",
        "risk",
        "binding_key",
        "failed_goal_id",
    ):
        _text(record[key], reason)
    _require(
        record["role"] in ("SWE", "DEV"),
        reason,
        "A standalone disposition applies only to a writer.",
    )
    for key in (
        "intent_sha256",
        "policy_hash",
        "evidence",
        "history_sha256",
        "authorization",
        "strategy_sha256",
        "assignment_sha256",
        "grant_sha256",
    ):
        _sha(record[key], reason)
    _sha(record["failed_assignment_id"], reason)
    try:
        dispatch._uuid4(record["worker"], "Invalid disposition worker.")
    except ValueError:
        raise delivery.Hold(
            reason, "Expected the original engineer identity."
        ) from None
    for key in ("baseline", "rejected_commit"):
        _commit(record[key], reason)
    route = record["route"]
    _require(
        isinstance(route, dict)
        and set(route) == set(_ROUTE_KEYS)
        and all(
            isinstance(route[key], str) and bool(route[key].strip())
            for key in _ROUTE_KEYS
            if key != "effort"
        )
        and (
            route["effort"] is None
            or (isinstance(route["effort"], str) and bool(route["effort"].strip()))
        ),
        reason,
        "The disposition route is incomplete.",
    )
    _require(
        type(record["round"]) is int and record["round"] >= 1,
        reason,
        "Invalid disposition round.",
    )
    _require(
        type(record["remaining_budget"]) is int and record["remaining_budget"] > 0,
        reason,
        "Invalid remaining budget.",
    )
    _deadline(record["original_expires_at"], reason)
    _deadline(record["placement_expires_at"], reason)
    _deadline(record["expires_at"], reason)
    _text(record["approach"], reason, multiline=True)
    _text(record["verification_plan"], reason, multiline=True)
    _require(
        record["strategy_sha256"] == _strategy(record["approach"]),
        reason,
        "The disposition strategy digest is inconsistent.",
    )
    _require(
        isinstance(record["prior_authorizations"], list)
        and len(record["prior_authorizations"]) == record["round"] - 2,
        reason,
        "Supply the original round-two and later decisions in order.",
    )
    history = record["rejection_history"]
    _require(
        isinstance(history, list) and len(history) == record["round"],
        reason,
        "Invalid rejection chain.",
    )
    normalized = []
    try:
        for index, entry in enumerate(history, 1):
            value = dispatch._history_entry(entry, index)
            _require(value == entry, reason, "Unexpected rejection history fields.")
            _require(
                "evidence_path" not in value,
                reason,
                "The disposition must not retain a local evidence path.",
            )
            _require(
                "goal_id" in value, reason, "Rejection history needs the original goal."
            )
            normalized.append(value)
    except ValueError:
        raise delivery.Hold(
            reason, "Verify the complete effective rejection chain."
        ) from None
    _require(
        dispatch._history_digest(normalized) == record["history_sha256"],
        reason,
        "The rejection chain digest changed.",
    )
    last = normalized[-1]
    _require(
        last["assignment_id"] == record["failed_assignment_id"]
        and last.get("goal_id") == record["failed_goal_id"]
        and last["evidence"] == record["evidence"]
        and last["rejected_commit"] == record["rejected_commit"],
        reason,
        "The disposition does not end at the parked failure.",
    )
    _require(
        record["baseline"] != record["rejected_commit"],
        reason,
        "The rejected revision must differ from the baseline.",
    )
    _require(
        record["placement_expires_at"] <= record["original_expires_at"]
        and record["expires_at"] <= record["original_expires_at"],
        reason,
        "The disposition cannot extend or exceed its terms.",
    )
    return record


def lookup(project: str, failed_assignment_id: str) -> tuple[dict, str, str]:
    """Immutable lookup used at preflight, dispatch and readback."""
    path = _path(project, failed_assignment_id)
    try:
        info = path.lstat()
    except FileNotFoundError:
        raise delivery.Hold(
            "standalone_disposition_required",
            "Obtain one trusted operator disposition for the parked standalone writer.",
        ) from None
    except OSError:
        raise delivery.Hold(
            "standalone_disposition_invalid", "Verify the private delivery directory."
        ) from None
    if (
        not stat.S_ISREG(info.st_mode)
        or info.st_uid != os.getuid()
        or info.st_nlink != 1
        or info.st_mode & 0o077
    ):
        raise delivery.Hold(
            "standalone_disposition_invalid",
            "Expected one private owner-only disposition file.",
        )
    try:
        record, _ = guidance._json(path, private=True)
    except (OSError, ValueError):
        raise delivery.Hold(
            "standalone_disposition_invalid",
            "Expected one private disposition JSON object.",
        ) from None
    _validate_shape(record)
    _require(
        record["failed_assignment_id"] == failed_assignment_id,
        "standalone_disposition_invalid",
        "The disposition file does not match its identity.",
    )
    return record, guidance._hash(record), identity(project, failed_assignment_id)


def read(config_dir: Path, failed_assignment_id: str) -> dict:
    """Operator readback of the exact private disposition and its digest."""
    project = guidance._config(config_dir)[0]
    record, digest, key = lookup(project, failed_assignment_id)
    return dict(identity=key, digest=digest, record=record)


def _with_ledger(project: str, db, reader):
    if db is not None:
        try:
            return reader(db)
        except delivery.Hold:
            raise
        except (OSError, ValueError, sqlite3.Error) as error:
            raise delivery.Hold(
                "standalone_ambiguous_state",
                str(error) or "The standalone writer ledger is unreadable.",
            ) from None
    try:
        path = guidance._state_file(project, create=False)
    except FileNotFoundError:
        raise delivery.Hold(
            "missing_history", "Recover the original standalone writer ledger."
        ) from None
    try:
        with closing(
            sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=2)
        ) as live:
            live.execute("BEGIN")
            return reader(live)
    except delivery.Hold:
        raise
    except (OSError, ValueError, sqlite3.Error):
        raise delivery.Hold(
            "missing_history", "Recover the original standalone writer ledger."
        ) from None


def _stamp_before(stamp: object, ceiling: object) -> bool:
    try:
        return (
            isinstance(stamp, str)
            and bool(_STAMP.fullmatch(stamp))
            and isinstance(ceiling, str)
            and bool(_STAMP.fullmatch(ceiling))
            and datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ")
            <= datetime.strptime(ceiling, "%Y-%m-%dT%H:%M:%SZ")
        )
    except ValueError:
        return False


def _ledger_check(
    db,
    record: dict,
    history: list[dict],
    place: dict,
    fields: dict,
    intent: dict,
    path: Path,
    settings: dict,
) -> dict:
    """Verify the complete effective standalone writer chain in the ledger."""
    from . import dispatch

    tables = (
        {
            row[0]
            for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")
        }
        if db is not None
        else set()
    )
    _require(
        db is not None and {"dispatch", "pins", "results", "supervised"} <= tables,
        "missing_history",
        "Restore the original standalone writer ledger.",
    )
    has_reassessments = "reassessments" in tables
    slot = guidance._hash([place["project_id"], place["workspace_id"]])
    chain_goals = [entry["goal_id"] for entry in history]
    _require(
        len(set(chain_goals)) == len(chain_goals),
        "standalone_ambiguous_state",
        "The rejection chain repeats an original goal.",
    )
    prompt_hashes = []
    prior_strategies = set()
    minimum_budget = None
    previous_budget = None
    reassessed_head = None
    instruction_scope = None
    failed_pin_scope = None
    previous_route = None
    states = {}
    last_attempt = None
    resume = False
    for index, entry in enumerate(history):
        goal = entry["goal_id"]
        row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
        _require(
            row is not None,
            "standalone_ambiguous_state",
            "The rejection chain has no original order.",
        )
        try:
            state = direct._mapping(
                json.loads(row[0], object_pairs_hook=direct._unique)
            )
        except (TypeError, ValueError):
            raise delivery.Hold(
                "standalone_ambiguous_state", "The original order is unreadable."
            ) from None
        _require(
            not state.get("delivery")
            and not state.get("review_required")
            and not state.get("review_binding"),
            "standalone_mismatch",
            "The original order is not an unadopted standalone writer.",
        )
        states[goal] = state
        if state.get("review_paused"):
            raise delivery.Hold(
                "standalone_paused", "Resume or reconcile the paused episode first."
            )
        if state.get("phase") != "accepted":
            _require(
                state.get("phase")
                in ("placing", "capacity", "sending", "checking", "resuming"),
                "standalone_ambiguous_state",
                "Unknown original order phase.",
            )
            raise delivery.Hold(
                "standalone_pending_effects",
                "Reconcile the pending standalone effect first.",
            )
        recovery = state.get("recovery")
        if isinstance(recovery, dict):
            steps = recovery.get("attempts") or []
            if not isinstance(steps, list) or any(
                not isinstance(step, dict) or not step.get("accepted_id")
                for step in steps
            ):
                raise delivery.Hold(
                    "standalone_pending_effects",
                    "Reconcile the pending continuation first.",
                )
        _require(
            state.get("slot") == slot,
            "standalone_mismatch",
            "The original workspace or project changed.",
        )
        # Settled watches are normally retired. The accepted order retains the
        # commitment, peer input and parent. Never ignore a conflicting live watch.
        watch = state.get("watch_intent")
        _sha(watch, "standalone_stale_authority")
        _require(
            state.get("watch_rechecks")
            and state.get("parent_delivery")
            and isinstance(recovery, dict)
            and recovery.get("watch") == watch,
            "standalone_stale_authority",
            "Missing original watch evidence.",
        )
        supervised = db.execute(
            "SELECT request FROM supervised WHERE goal=?", (goal,)
        ).fetchone()
        if supervised is not None:
            try:
                request = direct._mapping(
                    json.loads(supervised[0], object_pairs_hook=direct._unique)
                )
            except (TypeError, ValueError):
                raise delivery.Hold(
                    "standalone_stale_authority", "Unreadable original watch."
                ) from None
            _require(
                request.get("goal_id") == goal
                and request.get("parent") == record["owner"]
                and request.get("binding") == record["binding_key"]
                and guidance._hash(request.get("grant")) == record["grant_sha256"]
                and guidance._hash(request) == watch,
                "standalone_stale_authority",
                "Changed owner, binding or watch grant.",
            )
        attempts = state.get("attempts")
        _require(
            isinstance(attempts, list) and attempts and isinstance(attempts[-1], dict),
            "standalone_ambiguous_state",
            "The original order has no accepted attempt.",
        )
        attempt = attempts[-1]
        last_attempt = attempt
        route = {key: attempt.get(key) for key in _ROUTE_KEYS}
        _require(
            all(
                isinstance(route[key], str) and bool(route[key].strip())
                for key in _ROUTE_KEYS
                if key != "effort"
            )
            and (
                route["effort"] is None
                or (isinstance(route["effort"], str) and bool(route["effort"].strip()))
            ),
            "standalone_mismatch",
            "The original assignment route changed.",
        )
        try:
            effective = dispatch._effective(state)
            effective_route = {key: effective.get(key) for key in _ROUTE_KEYS}
            origin_route, _ = dispatch._admitted_route(
                state,
                dict(
                    effective_route,
                    failed_assignment_id=entry["assignment_id"],
                    agent_id=record["worker"],
                ),
            )
        except (KeyError, TypeError, ValueError) as error:
            if isinstance(error, delivery.Hold):
                raise
            raise delivery.Hold(
                "standalone_mismatch",
                str(error) or "Verify the original assignment route.",
            ) from None
        _require(
            all(origin_route.get(key) == route[key] for key in _ROUTE_KEYS)
            and (
                previous_route is None
                or all(
                    route[key] == previous_route[key]
                    for key in dispatch._ROUTE_CONTINUITY
                )
            ),
            "standalone_mismatch",
            "The correction route history changed.",
        )
        # Each correction proves the preceding failed assignment's exact route.
        failed_route, previous_route = previous_route, effective_route
        _require(
            attempt.get("assignment_id") == entry["assignment_id"]
            and attempt.get("agent_id") == record["worker"]
            and attempt.get("work_key") == [record["role"], record["task"]]
            and attempt.get("writer_epic") is None
            and isinstance(attempt.get("accepted_id"), str)
            and bool(attempt["accepted_id"])
            and attempt.get("placement_commit")
            == (
                record["baseline"]
                if index == 0
                else history[index - 1]["rejected_commit"]
            ),
            "standalone_mismatch",
            "The original assignment or worker changed.",
        )
        if index == 0:
            _require(
                attempt.get("placement_expiry") == record["original_expires_at"],
                "standalone_mismatch",
                "The original baseline or ceiling changed.",
            )
        else:
            _require(
                _stamp_before(
                    attempt.get("placement_expiry"), record["original_expires_at"]
                ),
                "standalone_mismatch",
                "An earlier correction extended the original ceiling.",
            )
        parent = attempt.get("parent_input")
        _require(
            isinstance(parent, dict)
            and parent.get("owner") == record["owner"]
            and parent.get("id") == attempt["accepted_id"]
            and attempt.get("consequential_writer") is True,
            "standalone_stale_authority",
            "Verify the supervised parent and accepted input.",
        )
        if has_reassessments:
            pin = db.execute(
                """
                SELECT p.goal_id,p.prompt_hash,r.outcome,r.evidence_hash,
                       a.original_evidence_hash,a.evidence_hash,p.scope
                  FROM pins p
                  LEFT JOIN results r USING(assignment_id)
                  LEFT JOIN reassessments a USING(assignment_id)
                 WHERE p.assignment_id=?
            """,
                (entry["assignment_id"],),
            ).fetchone()
        else:
            pin = db.execute(
                """
                SELECT p.goal_id,p.prompt_hash,r.outcome,r.evidence_hash,
                       NULL,NULL,p.scope
                  FROM pins p
                  LEFT JOIN results r USING(assignment_id)
                 WHERE p.assignment_id=?
            """,
                (entry["assignment_id"],),
            ).fetchone()
        _require(
            pin is not None
            and pin[0] == goal
            and isinstance(pin[1], str)
            and bool(re.fullmatch(r"[0-9a-f]{64}", pin[1])),
            "standalone_ambiguous_state",
            "The rejection chain has no original pin.",
        )
        if index == len(history) - 1:
            failed_pin_scope = pin[6]
        _require(
            attempt.get("prompt_hash") == pin[1],
            "standalone_mismatch",
            "The original prompt pin changed.",
        )
        prompt_hashes.append(pin[1])
        try:
            outcome, evidence = dispatch._effective_result(
                pin[2], pin[3], pin[4], pin[5]
            )
        except ValueError as error:
            raise delivery.Hold("standalone_mismatch", str(error)) from None
        _require(
            outcome == "failed" and evidence == entry["evidence"],
            "standalone_mismatch",
            "Rejection history does not match recorded effective failures.",
        )
        if index == len(history) - 1 and pin[5] is not None:
            _require(
                pin[4] == pin[3],
                "standalone_mismatch",
                "The adverse reassessment does not bind the verified result.",
            )
            reassessed_head = pin[4]
        if index == 0:
            _require(
                not state.get("correction_proof")
                and "correction" not in attempt
                and attempt.get("placement_commit") == record["baseline"]
                and attempt.get("placement_expiry") == record["original_expires_at"],
                "standalone_mismatch",
                "The original baseline or ceiling changed.",
            )
            continue
        proof = state.get("correction_proof")
        _require(
            isinstance(proof, dict),
            "standalone_ambiguous_state",
            "The correction history proof is missing.",
        )
        _require(
            proof.get("failed_assignment_id") == history[index - 1]["assignment_id"]
            and proof.get("failed_goal_id") == history[index - 1]["goal_id"]
            and proof.get("evidence") == history[index - 1]["evidence"]
            and proof.get("rejected_commit") == history[index - 1]["rejected_commit"]
            and proof.get("history")
            in (
                dispatch._history_digest(history[:index]),
                guidance._hash(history[:index]),
            )
            and proof.get("lineage")
            == [
                [item["assignment_id"], item["goal_id"], item["evidence"]]
                for item in history[:index]
            ]
            and proof.get("round") == index
            and proof.get("original_commit") == record["baseline"]
            and proof.get("original_expires_at") == record["original_expires_at"]
            and proof.get("prior_owner") == record["owner"]
            and proof.get("agent_id") == record["worker"]
            and proof.get("role") == record["role"]
            and proof.get("operation") == record["operation"]
            and proof.get("risk") == record["risk"]
            and proof.get("binding_key") == record["binding_key"]
            and proof.get("policy_hash") == record["policy_hash"]
            and proof.get("slot") == slot
            and proof.get("prompt_hash") == prompt_hashes[index - 1]
            and isinstance(proof.get("intent_id"), str)
            and bool(proof["intent_id"])
            and state.get("correction_intent_id") == proof["intent_id"]
            and all(proof.get(key) == failed_route[key] for key in _ROUTE_KEYS),
            "standalone_mismatch",
            "The correction history proof changed.",
        )
        correction = attempt.get("correction")
        _require(
            isinstance(correction, dict)
            and correction.get("explicit") is True
            and correction.get("agent_id") == record["worker"]
            and correction.get("labels") == proof.get("labels")
            and correction.get("title") == proof.get("title")
            and isinstance(proof.get("labels"), dict)
            and isinstance(proof.get("title"), str),
            "standalone_mismatch",
            "The original engineer assignment labels changed.",
        )
        if index >= 2:
            prior = record["prior_authorizations"][index - 2]
            _require(
                isinstance(prior, dict)
                and prior.get("goal") == goal
                and prior.get("owner") == record["owner"]
                and prior.get("worker") == record["worker"]
                and prior.get("evidence") == proof["evidence"]
                and guidance._hash(prior) == proof.get("authorization_sha256"),
                "standalone_mismatch",
                "Recover the exact prior authorization.",
            )
            prior_strategies.add(_strategy(_text(prior.get("reason"), multiline=True)))
            _require(
                isinstance(proof.get("authorization_sha256"), str)
                and bool(re.fullmatch(r"[0-9a-f]{64}", proof["authorization_sha256"])),
                "standalone_mismatch",
                "A repeated correction lost its original recovery authorization.",
            )
        budget = proof.get("remaining_budget")
        if budget is not None:
            _require(
                type(budget) is int and budget > 0,
                "standalone_mismatch",
                "The recorded remaining budget changed.",
            )
            _require(
                previous_budget is None or budget <= previous_budget,
                "standalone_mismatch",
                "An earlier correction extended the original remaining budget.",
            )
            previous_budget = budget
            minimum_budget = (
                budget if minimum_budget is None else min(minimum_budget, budget)
            )
        if "strategy_sha256" in proof:
            _sha(proof["strategy_sha256"], "standalone_mismatch")
            prior_strategies.add(proof["strategy_sha256"])
        if index == len(history) - 1:
            instruction_scope = attempt.get("instruction_scope")
            if instruction_scope is not None:
                _sha(instruction_scope, "standalone_mismatch")
    _require(
        "parked_work" in tables,
        "standalone_not_parked",
        "Record the verified adverse reassessment before requesting a trusted disposition.",
    )
    parked = db.execute(
        "SELECT owner,evidence FROM parked_work WHERE root=?",
        (history[0]["assignment_id"],),
    ).fetchone()
    try:
        parked_chain = json.loads(parked[1]) if parked is not None else None
    except (TypeError, ValueError):
        parked_chain = None
    expected_chain = [
        [e["assignment_id"], e["goal_id"], e["evidence"]] for e in history
    ]
    _require(
        parked is not None
        and parked[0] == record["owner"]
        and isinstance(parked_chain, list)
        and 2 <= len(parked_chain) <= len(expected_chain)
        and parked_chain == expected_chain[: len(parked_chain)],
        "standalone_not_parked",
        "Reconcile the original parked standalone episode.",
    )
    for entry in history:
        findings = entry.get("findings")
        items = (
            [findings]
            if isinstance(findings, str)
            else (findings if isinstance(findings, list) else [])
        )
        for item in items:
            if isinstance(item, str) and item.strip():
                prior_strategies.add(_strategy(item))
    _require(
        record["strategy_sha256"] not in prior_strategies,
        "standalone_mismatch",
        "Diagnose the new evidence and change the recovery strategy.",
    )
    if minimum_budget is not None:
        _require(
            record["remaining_budget"] <= minimum_budget,
            "standalone_mismatch",
            "The disposition cannot extend the original remaining budget.",
        )
    if previous_route is not None:
        _require(
            all(record["route"][key] == previous_route[key] for key in _ROUTE_KEYS),
            "standalone_mismatch",
            "The original assignment route changed.",
        )
    try:
        dispatch._switch_chain(
            states,
            {
                "lineage": [
                    [e["assignment_id"], e["goal_id"], e["evidence"]] for e in history
                ],
                "slot": slot,
                "agent_id": record["worker"],
            },
            record["route"],
            settings,
            record["binding_key"],
        )
    except (KeyError, TypeError, ValueError) as error:
        if isinstance(error, delivery.Hold):
            raise
        raise delivery.Hold(
            "standalone_mismatch", str(error) or "Verify the provider switch history."
        ) from None
    if isinstance(last_attempt, dict):
        previous_until = last_attempt.get("placement_expiry") or last_attempt.get(
            "send_expiry"
        )
        if isinstance(previous_until, str):
            _require(
                _stamp_before(record["placement_expires_at"], previous_until),
                "standalone_mismatch",
                "Correction cannot extend the failed assignment budget.",
            )
    try:
        reconstructed = dispatch._correction_scope(
            record["project"], path, intent, record["failed_goal_id"]
        )
    except (KeyError, TypeError, ValueError) as error:
        if isinstance(error, delivery.Hold):
            raise
        raise delivery.Hold(
            "standalone_stale_authority",
            str(error) or "Verify the original guidance scope.",
        ) from None
    _require(
        failed_pin_scope == reconstructed["scope"]
        and record["failed_assignment_id"] == reconstructed["assignment_id"],
        "standalone_stale_authority",
        "Restore the original guidance scope and policy before dispatch.",
    )
    digest = guidance._hash(record)
    current_goal = fields["goal_id"]
    _require(
        current_goal not in chain_goals and current_goal != record["failed_goal_id"],
        "standalone_mismatch",
        "Use a new goal for the trusted correction.",
    )
    settled_readers = set()
    for other_goal, raw in db.execute("SELECT goal, body FROM dispatch"):
        try:
            state = direct._mapping(json.loads(raw, object_pairs_hook=direct._unique))
        except (TypeError, ValueError):
            raise delivery.Hold(
                "standalone_ambiguous_state", "Another dispatch record is unreadable."
            ) from None
        proof = (
            state.get("correction_proof")
            if isinstance(state.get("correction_proof"), dict)
            else {}
        )
        disposition = proof.get("standalone_disposition")
        matched = isinstance(disposition, dict) and disposition.get("sha256") == digest
        if matched:
            _require(
                other_goal == current_goal,
                "standalone_disposition_used",
                "The disposition was already used for another order.",
            )
            _require(
                disposition.get("identity")
                == identity(record["project"], record["failed_assignment_id"])
                and disposition.get("strategy_sha256") == record["strategy_sha256"],
                "standalone_mismatch",
                "The admitted disposition binding changed.",
            )
        if other_goal in chain_goals:
            continue
        if other_goal == current_goal:
            _require(
                matched
                and proof.get("failed_assignment_id") == record["failed_assignment_id"]
                and proof.get("failed_goal_id") == record["failed_goal_id"]
                and proof.get("intent_id") == record["intent_id"]
                and proof.get("evidence") == record["evidence"]
                and proof.get("rejected_commit") == record["rejected_commit"]
                and proof.get("strategy_sha256") == record["strategy_sha256"]
                and state.get("slot") == slot,
                "standalone_mismatch",
                "Another intent already uses this parked episode.",
            )
            resume = (
                state.get("phase") in ("sending", "accepted", "checking", "resuming")
                and isinstance((state.get("recovery") or {}).get("checkout"), str)
                and state.get("swe_identity") is not None
            )
            continue
        if proof.get("failed_assignment_id") == record["failed_assignment_id"]:
            if not dispatch._settled_unsent(db, other_goal, state):
                raise delivery.Hold(
                    "standalone_pending_effects",
                    "Reconcile the existing correction before authorizing another.",
                )
            continue
        if state.get("slot") == slot:
            attempts = state.get("attempts") or []
            reader = attempts[-1] if attempts else {}
            if (
                not supervision.pending_review(db, other_goal)
                and not state.get("review_paused")
                and (
                    dispatch._settled_unsent(db, other_goal, state)
                    or (
                        state.get("phase") == "accepted"
                        and reader.get("accepted_id")
                        and reader.get("work_key")
                        in (["QA", record["task"]], ["AUD", record["task"]])
                        and dispatch._verified_elsewhere(db, reader, other_goal)
                    )
                )
            ):
                settled_readers.add(other_goal)
                continue
            raise delivery.Hold(
                "standalone_ambiguous_state",
                "Another assignment holds this standalone checkout.",
            )
    if "slots" in tables:
        holder = db.execute("SELECT goal FROM slots WHERE slot=?", (slot,)).fetchone()
        if holder:
            _require(
                holder[0] in chain_goals
                or holder[0] == current_goal
                or holder[0] in settled_readers,
                "standalone_ambiguous_state",
                "Another assignment holds this standalone checkout.",
            )
    return dict(
        resume=resume,
        reassessed_head=reassessed_head,
        instruction_scope=instruction_scope,
    )


def _verify_commits(record: dict, history: list[dict]) -> None:
    root = Path(record["cwd"])
    if any(
        name in os.environ
        for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR")
    ):
        raise delivery.Hold(
            "standalone_checkout_changed", "Inherited Git checkout override."
        )
    try:
        _require(
            root.is_absolute() and root.resolve(strict=True) == root,
            "standalone_checkout_changed",
            "Verify the exact standalone checkout.",
        )
        if reconciliation._git(
            root, "rev-parse", "--show-toplevel"
        ).decode().strip() != str(root):
            raise ValueError
        previous = record["baseline"]
        for commit in [
            record["baseline"],
            *(item["rejected_commit"] for item in history),
        ]:
            if reconciliation._git(root, "cat-file", "-t", commit) != b"commit\n":
                raise ValueError
        for item in history:
            current = item["rejected_commit"]
            reconciliation._git(root, "merge-base", "--is-ancestor", previous, current)
            previous = current
    except (OSError, ValueError):
        raise delivery.Hold(
            "standalone_checkout_changed",
            "Verify the original baseline and rejected revisions.",
        ) from None


def _verify_evidence(record: dict, intent: dict, reassessed_head: str | None) -> None:
    from . import dispatch

    locator = Path(_text(intent.get("evidence_path"), "standalone_mismatch"))
    _require(
        locator.is_absolute(),
        "standalone_mismatch",
        "Expected an absolute failed review evidence path.",
    )
    try:
        receipt, digest = guidance._json(locator, guidance._MAX_EVIDENCE_BYTES)
    except (OSError, ValueError):
        raise delivery.Hold(
            "standalone_mismatch", "Recover the independent failed review evidence."
        ) from None
    _require(
        isinstance(receipt, dict),
        "standalone_mismatch",
        "Recover the independent failed review evidence.",
    )
    review = receipt.get("evidence")
    original = receipt.get("original_evidence_hash")
    _require(
        digest == record["evidence"]
        and receipt.get("assignment_id") == record["failed_assignment_id"]
        and receipt.get("outcome") == "failed"
        and receipt.get("executor") == record["worker"]
        and isinstance(receipt.get("verifier"), str)
        and dispatch._CORRECTION_UUID.fullmatch(receipt["verifier"])
        and receipt["verifier"]
        not in (
            record["worker"],
            record["owner"],
            (intent.get("recovery_authorization") or {}).get("worker"),
        )
        and isinstance(review, dict)
        and bool(review)
        and review.get("module_placement") == intent.get("module_placement")
        and review.get("revision") == record["rejected_commit"]
        and (
            original == reassessed_head
            if reassessed_head is not None
            else original is None
        ),
        "standalone_mismatch",
        "Review evidence must identify the independent verifier, worker and rejected revision.",
    )


def verify(
    record: dict,
    *,
    project: str,
    fields: dict,
    place: dict,
    intent: dict,
    history: list[dict],
    binding: str,
    policy_hash: str,
    owner: str,
    path: Path,
    route: dict | None = None,
    mode: str | None = None,
    db=None,
) -> dict:
    """Recheck one disposition against its correction order and full ledger chain."""
    from . import dispatch

    _validate_shape(record)
    digest = guidance._hash(record)
    reason = "standalone_disposition_mismatch"
    _require(record["project"] == project, reason, "The disposition project changed.")
    topic = place.get("ticket_topic")
    _require(
        is_standalone(place),
        reason,
        "A trusted disposition applies only to an unadopted standalone ticket.",
    )
    _require(
        isinstance(topic, str)
        and bool(topic.strip())
        and topic.strip() == topic
        and topic.isprintable()
        and len(topic) <= 120
        and "•" not in topic,
        reason,
        "The standalone ticket topic changed.",
    )
    for key in ("project_id", "workspace_id", "task", "cwd", "ticket_topic"):
        _require(
            place.get(key) == record[key], reason, "The disposition placement changed."
        )
    _require(
        place.get("commit") == record["rejected_commit"]
        and place.get("expires_at") == record["placement_expires_at"],
        reason,
        "The disposition placement changed.",
    )
    _require(
        fields.get("goal_id") == record["goal_id"]
        and fields.get("role") == record["role"]
        and fields.get("operation") == record["operation"]
        and fields.get("risk") == record["risk"]
        and guidance._hash(fields) == record["assignment_sha256"],
        reason,
        "The correction assignment changed.",
    )
    _require(
        binding == record["binding_key"], reason, "The disposition binding changed."
    )
    _require(
        intent.get("id") == record["intent_id"]
        and intent.get("prior_owner") == record["owner"] == owner
        and intent.get("agent_id") == record["worker"]
        and intent.get("failed_goal_id") == record["failed_goal_id"]
        and intent.get("failed_assignment_id") == record["failed_assignment_id"]
        and intent.get("evidence") == record["evidence"]
        and intent.get("rejected_commit") == record["rejected_commit"]
        and intent.get("original_commit") == record["baseline"]
        and intent.get("original_expires_at") == record["original_expires_at"]
        and intent.get("remaining_budget") == record["remaining_budget"]
        and intent.get("binding_key") == record["binding_key"]
        and intent.get("policy_hash") == record["policy_hash"],
        reason,
        "The correction intent does not match the trusted disposition.",
    )
    _require(
        policy_hash == record["policy_hash"],
        "standalone_stale_authority",
        "Restore the selected original policy before dispatch.",
    )
    route_value = {key: intent.get(key) for key in _ROUTE_KEYS}
    _require(route_value == record["route"], reason, "The disposition route changed.")
    _require(
        _intent_digest(intent) == record["intent_sha256"],
        reason,
        "The correction intent changed after publication.",
    )
    authorization = intent.get("recovery_authorization")
    _require(
        isinstance(authorization, dict)
        and set(authorization) == {"owner", "worker", "goal", "evidence", "reason"}
        and authorization["owner"] == record["owner"]
        and authorization["worker"] == record["worker"]
        and authorization["worker"] != "auto"
        and authorization["worker"] != record["owner"]
        and authorization["goal"] == fields["goal_id"]
        and authorization["evidence"] == record["evidence"]
        and isinstance(authorization.get("reason"), str)
        and bool(authorization["reason"].strip()),
        reason,
        "The lead authorization must name the original owner, same worker and evidence.",
    )
    _require(
        _strategy(authorization["reason"]) == record["strategy_sha256"]
        and _normalized(authorization["reason"]) == _normalized(record["approach"]),
        reason,
        "The correction reason must match the approved repair approach.",
    )
    _require(
        isinstance(history, list)
        and len(history) == record["round"]
        and type(intent.get("round")) is int
        and intent["round"] == record["round"]
        and record["round"] >= 4,
        reason,
        "The complete rejection chain is required.",
    )
    stripped = [
        {key: value for key, value in entry.items() if key != "evidence_path"}
        for entry in history
    ]
    _require(
        stripped == record["rejection_history"]
        and dispatch._history_digest(history) == record["history_sha256"],
        reason,
        "The complete effective rejection chain changed.",
    )
    _require(
        len({entry["evidence"] for entry in history}) == record["round"]
        and all(
            isinstance(entry.get("goal_id"), str) and entry["goal_id"]
            for entry in history
        )
        and len({entry["goal_id"] for entry in history}) == record["round"],
        "standalone_mismatch",
        "Repeated recovery needs fresh independent evidence and complete goals.",
    )
    now = datetime.now(timezone.utc)
    _require(
        now < _deadline(record["expires_at"], reason),
        "standalone_disposition_expired",
        "Obtain a fresh trusted decision before the original ceiling.",
    )
    _require(
        now < _deadline(record["original_expires_at"], reason),
        "hard_deadline",
        "The original assignment budget expired.",
    )
    _require(
        now < _deadline(record["placement_expires_at"], reason),
        "standalone_disposition_expired",
        "Obtain a fresh placement before the original ceiling.",
    )
    try:
        settings = dispatch._policy(path, binding, fields["role"], live=False)
        _require(
            binding in settings.get("watch_bindings", []),
            "standalone_stale_authority",
            "Restore the supervised watch binding before dispatch.",
        )
    except ValueError:
        raise delivery.Hold(
            "standalone_stale_authority", "Verify the current supervised binding."
        ) from None

    detail = _with_ledger(
        project,
        db,
        lambda live: _ledger_check(
            live, record, history, place, fields, intent, path, settings
        ),
    )
    _verify_commits(record, history)
    if detail["resume"]:
        dispatch._verified_identity(place, resume=True)
    else:
        verify_checkout(place, baseline=record["baseline"])
    if detail.get("instruction_scope") is not None:
        try:
            scope = dispatch._instruction_scope(place, resume=detail["resume"])
        except ValueError as error:
            raise delivery.Hold(
                "standalone_checkout_changed",
                str(error) or "Verify the original workspace and instructions.",
            ) from None
        _require(
            scope == detail["instruction_scope"],
            "standalone_checkout_changed",
            "The original workspace or instruction sources changed.",
        )
    _verify_evidence(record, intent, detail["reassessed_head"])
    return dict(
        identity=identity(project, record["failed_assignment_id"]),
        sha256=digest,
        expires_at=record["expires_at"],
        strategy_sha256=record["strategy_sha256"],
    )


def send_window(state: dict, placement_expiry: str) -> str:
    """Repeat the decision deadline check after slow placement and host reads."""
    decision = (state.get("correction_proof") or {}).get("standalone_disposition")
    if decision is None:
        return placement_expiry
    until = min(placement_expiry, decision["expires_at"])
    reason = "standalone_disposition_expired"
    _require(
        datetime.now(timezone.utc) < _deadline(until, reason),
        reason,
        "The authorized standalone send window has ended.",
    )
    return until


def preflight(
    project: str,
    db,
    *,
    config_dir: Path,
    binding: str,
    fields: dict,
    place: dict,
    intent: dict,
) -> None:
    """Read-only preflight lookup. Missing or stale trust stays held."""
    from . import dispatch

    if not (
        is_standalone(place)
        and isinstance(intent.get("round"), int)
        and intent["round"] >= 4
    ):
        return
    _require(
        config_dir is not None,
        "invalid_placement",
        "Use the selected project config directory.",
    )
    try:
        history = [
            dispatch._history_entry(entry, index)
            for index, entry in enumerate(intent.get("rejection_history", []), 1)
        ]
    except (KeyError, TypeError, ValueError):
        raise delivery.Hold(
            "standalone_disposition_invalid",
            "Verify the complete effective rejection chain.",
        ) from None
    record, _, _ = lookup(project, intent.get("failed_assignment_id", ""))
    try:
        policy_hash = hashlib.sha256(direct._fleet_bytes(Path(config_dir))).hexdigest()
    except (OSError, ValueError):
        raise delivery.Hold(
            "standalone_stale_authority", "Verify the selected project policy."
        ) from None
    verify(
        record,
        project=project,
        fields=fields,
        place=place,
        intent=intent,
        history=history,
        binding=binding,
        policy_hash=policy_hash,
        owner=record["owner"],
        path=Path(config_dir),
        db=db,
    )


def verify_checkout(place: dict, *, baseline: str | None = None) -> None:
    """The exact clean checkout and owner bundle are present before use."""
    try:
        role = verified_qa.bundle_role(place)
        if role == "SWE":
            verified_qa.require_pin(place)
            verified_qa.writer_checkout(
                Path(place["cwd"]), place["commit"], baseline=baseline
            )
        elif role:
            verified_qa.require_pin(place)
            verified_qa.checkout(Path(place["cwd"]), place["commit"])
        else:
            verified_qa.checkout(Path(place["cwd"]), place["commit"])
    except (OSError, ValueError) as error:
        raise delivery.Hold("standalone_checkout_changed", str(error)) from None


def _create(record: dict, key: str) -> None:
    folder = _folder(create=True)
    dest = folder / ("standalone-" + key + ".json")
    raw = json.dumps(
        record, sort_keys=True, separators=(",", ":"), ensure_ascii=True
    ).encode()
    with tempfile.NamedTemporaryFile(dir=folder, delete=False) as output:
        tmp = Path(output.name)
        output.write(raw)
        output.flush()
        os.fsync(output.fileno())
    try:
        os.chmod(tmp, 0o600)
        try:
            os.link(tmp, dest)
        except FileExistsError:
            raise delivery.Hold(
                "standalone_disposition_conflict",
                "An existing disposition has different terms.",
            ) from None
        tmp.unlink()
        tmp = None
        fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
        saved, _ = guidance._json(dest, private=True)
        _require(
            saved == record,
            "standalone_disposition_invalid",
            "The disposition readback changed.",
        )
    finally:
        if tmp is not None:
            tmp.unlink(missing_ok=True)


def publish(
    config_dir: Path,
    assignment: Path,
    placement: Path,
    decision: dict,
    *,
    watch_grant=None,
    dry_run=False,
) -> str:
    """Trusted operator publication outside Paseo. One immutable record per episode."""
    from . import dispatch

    delivery._require(not os.environ.get("PASEO_AGENT_ID"), "operator_required")
    delivery._require(
        Path(config_dir).is_absolute()
        and Path(config_dir).resolve(strict=True) == Path(config_dir),
        "invalid_placement",
    )
    delivery._require(
        Path(assignment).is_absolute() and Path(placement).is_absolute(),
        "invalid_placement",
    )
    project = guidance._config(Path(config_dir))[0]
    fields = guidance._fields(Path(assignment), guidance._ASSIGNMENT)
    place = dispatch._placement(
        Path(placement), inspection=True, project=project, role=fields["role"]
    )
    _require(
        is_standalone(place),
        "standalone_required",
        "A trusted disposition applies only to a standalone ticket with no epic or delivery ID.",
    )
    title = fields["brief"].splitlines()[0]
    _require(
        title.startswith(f"{fields['role']} • {place['task']} • ")
        and len(title) <= 160,
        "standalone_disposition_invalid",
        "Require an assignment with the exact role, task title and supported risk.",
    )
    dispatch._workspace(place)
    _require(
        fields["role"] in ("SWE", "DEV"),
        "standalone_required",
        "A trusted disposition applies only to a supervised writer.",
    )
    intent = dispatch._correction(place)
    _require(
        isinstance(intent, dict),
        "standalone_disposition_invalid",
        "An explicit correction is required.",
    )
    missing = sorted(set(dispatch._CORRECTION_ROOT) - set(intent))
    _require(
        not missing, "standalone_disposition_invalid", "Incomplete correction intent."
    )
    _require(
        isinstance(decision, dict) and set(decision) == _DECISION_KEYS,
        "standalone_disposition_invalid",
        "Expected authorization, prior_authorizations, approach, verification_plan and expires_at.",
    )
    authorization = _sha(decision["authorization"])
    approach = _text(
        decision["approach"], "standalone_disposition_invalid", multiline=True
    )
    plan = _text(
        decision["verification_plan"], "standalone_disposition_invalid", multiline=True
    )
    expires = _deadline(decision["expires_at"], "standalone_disposition_invalid")
    try:
        intent_id = dispatch._nonempty(
            intent["id"], "Invalid correction intent identifier."
        )
        owner = dispatch._nonempty(
            intent["prior_owner"], "Missing original parent owner."
        )
        worker = dispatch._uuid4(
            intent["agent_id"],
            "Correction requires the full original engineer identity.",
        )
        failed_goal = dispatch._nonempty(
            intent["failed_goal_id"], "Invalid failed goal identifier."
        )
        failed_assignment = dispatch._sha_text(
            intent["failed_assignment_id"],
            dispatch._CORRECTION_DIGEST,
            "Invalid failed assignment identifier.",
        )
        evidence = dispatch._sha_text(
            intent["evidence"],
            dispatch._CORRECTION_DIGEST,
            "Invalid correction evidence digest.",
        )
        baseline = dispatch._sha_text(
            intent["original_commit"],
            dispatch._CORRECTION_COMMIT,
            "Invalid original qualified commit.",
        )
        rejected = dispatch._sha_text(
            intent["rejected_commit"],
            dispatch._CORRECTION_COMMIT,
            "Invalid rejected commit.",
        )
        policy_hash = dispatch._sha_text(
            intent["policy_hash"],
            dispatch._CORRECTION_DIGEST,
            "Invalid correction policy digest.",
        )
        binding = dispatch._nonempty(
            intent["binding_key"], "Invalid correction binding."
        )
        role = dispatch._nonempty(intent["role"], "Invalid correction role.")
        operation = dispatch._nonempty(
            intent["operation"], "Invalid correction operation."
        )
        risk = dispatch._nonempty(intent["risk"], "Invalid correction risk.")
        original_expires = dispatch._utc_deadline(
            intent["original_expires_at"], "Invalid original expiry."
        )
        place_expires = dispatch._utc_deadline(
            place["expires_at"], "Invalid placement expiry."
        )
        remaining = intent["remaining_budget"]
        _require(
            type(remaining) is int and remaining > 0,
            "standalone_disposition_invalid",
            "Invalid remaining budget.",
        )
        route = {}
        for key in _ROUTE_KEYS:
            value = intent.get(key)
            if key == "effort" and value is None:
                route[key] = None
            else:
                route[key] = dispatch._nonempty(value, "Invalid correction route.")
    except (KeyError, TypeError, ValueError) as error:
        if isinstance(error, delivery.Hold):
            raise
        raise delivery.Hold("standalone_disposition_invalid", str(error)) from None
    _require(
        role == fields["role"]
        and operation == fields["operation"]
        and risk == fields["risk"],
        "standalone_disposition_invalid",
        "The correction intent does not match its assignment.",
    )
    _require(
        role in ("SWE", "DEV"),
        "standalone_required",
        "A trusted disposition applies only to a writer.",
    )
    round_number = intent.get("round")
    _require(
        type(round_number) is int and round_number >= 4,
        "standalone_not_parked",
        "Only a parked standalone recovery beyond the ordinary limit needs a trusted disposition.",
    )
    history_raw = intent.get("rejection_history")
    _require(
        isinstance(history_raw, list) and bool(history_raw),
        "standalone_disposition_invalid",
        "Correction requires the rejection history.",
    )
    try:
        history = [
            dispatch._history_entry(entry, index)
            for index, entry in enumerate(history_raw, 1)
        ]
    except ValueError as error:
        raise delivery.Hold("standalone_disposition_invalid", str(error)) from None
    _require(
        len(history) == round_number,
        "standalone_disposition_invalid",
        "Correction rejection history is inconsistent.",
    )
    _require(
        history[-1]["assignment_id"] == failed_assignment
        and history[-1].get("goal_id") == failed_goal
        and history[-1]["evidence"] == evidence
        and history[-1]["rejected_commit"] == rejected
        and all(
            isinstance(entry.get("goal_id"), str) and entry["goal_id"]
            for entry in history
        ),
        "standalone_disposition_invalid",
        "Rejection history does not end at this failed assignment.",
    )
    _require(
        expires <= original_expires and place_expires <= original_expires,
        "standalone_disposition_invalid",
        "The disposition expiry must fit within the original placement ceiling.",
    )
    current_policy_hash = hashlib.sha256(
        direct._fleet_bytes(Path(config_dir))
    ).hexdigest()
    _require(
        policy_hash == current_policy_hash,
        "standalone_stale_authority",
        "Use the selected original policy for this standalone writer.",
    )
    current_grant = (watch_grant or supervision.registration)(config_dir, binding)
    _require(
        isinstance(current_grant, str) and current_grant.strip(),
        "standalone_stale_authority",
        "Verify the active supervised binding.",
    )
    strategy = _strategy(approach)
    record = {
        "assignment_sha256": guidance._hash(fields),
        "grant_sha256": guidance._hash(current_grant),
        "prior_authorizations": decision["prior_authorizations"],
        "schema": SCHEMA,
        "project": project,
        "project_id": place["project_id"],
        "workspace_id": place["workspace_id"],
        "task": place["task"],
        "ticket_topic": place["ticket_topic"],
        "cwd": place["cwd"],
        "goal_id": fields["goal_id"],
        "intent_id": intent_id,
        "intent_sha256": _intent_digest(intent),
        "owner": owner,
        "worker": worker,
        "role": role,
        "operation": operation,
        "risk": risk,
        "binding_key": binding,
        "policy_hash": policy_hash,
        "route": route,
        "baseline": baseline,
        "rejected_commit": rejected,
        "failed_goal_id": failed_goal,
        "failed_assignment_id": failed_assignment,
        "evidence": evidence,
        "round": round_number,
        "rejection_history": [
            {key: value for key, value in entry.items() if key != "evidence_path"}
            for entry in history
        ],
        "history_sha256": dispatch._history_digest(history),
        "original_expires_at": intent["original_expires_at"],
        "remaining_budget": remaining,
        "placement_expires_at": place["expires_at"],
        "expires_at": decision["expires_at"],
        "authorization": authorization,
        "approach": approach,
        "strategy_sha256": strategy,
        "verification_plan": plan,
    }
    _validate_shape(record)
    key = identity(project, failed_assignment)
    destination = _path(project, failed_assignment)
    with (
        nullcontext(True) if dry_run else supervision.owner(project, "publish-" + key)
    ) as held:
        delivery._require(held, "publisher_busy")
        existing = None
        if destination.exists() or destination.is_symlink():
            existing, existing_digest, _ = lookup(project, failed_assignment)
            if existing != record:
                raise delivery.Hold(
                    "standalone_disposition_conflict",
                    "An existing disposition for this parked standalone writer has different terms.",
                )
        dispatch._correction_validate(
            intent,
            fields=fields,
            place=place,
            path=Path(config_dir),
            binding=binding,
            owner=owner,
            bundle_role=verified_qa.bundle_role(place),
            policy_hash=current_policy_hash,
            route=None,
            mode=None,
            disposition_record=record,
        )
        _require(
            approach in fields["brief"] and plan in fields["brief"],
            "standalone_disposition_mismatch",
            "Give the engineer the approved approach and verification plan.",
        )
        _require(
            (watch_grant or supervision.registration)(config_dir, binding)
            == current_grant,
            "standalone_stale_authority",
            "The active grant changed.",
        )
        if existing is not None:
            return existing_digest
        if not dry_run:
            _create(record, key)
    return guidance._hash(record)


def revoke(config_dir: Path, failed_assignment_id: str) -> dict:
    """Rollback boundary: withdraw an unused disposition; never after admission."""
    delivery._require(not os.environ.get("PASEO_AGENT_ID"), "operator_required")
    project = guidance._config(Path(config_dir))[0]
    record, digest, key = lookup(project, failed_assignment_id)
    with supervision.owner(project, "publish-" + key) as held:
        delivery._require(held, "publisher_busy")

        def used(db):
            if not db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
            ).fetchone():
                return False
            return (
                db.execute(
                    """
                SELECT 1 FROM dispatch
                 WHERE json_extract(body,'$.correction_proof.standalone_disposition.sha256')=?
            """,
                    (digest,),
                ).fetchone()
                is not None
            )

        # Serialize the unused check and removal with dispatch's BEGIN IMMEDIATE.
        try:
            database = guidance._state_file(project, create=False)
            with closing(
                sqlite3.connect(database.as_uri() + "?mode=rw", uri=True, timeout=2)
            ) as db:
                db.execute("BEGIN IMMEDIATE")
                _require(
                    db.execute(
                        "SELECT 1 FROM dispatch WHERE goal=?",
                        (record["failed_goal_id"],),
                    ).fetchone(),
                    "missing_history",
                )
                _require(
                    not used(db),
                    "standalone_disposition_used",
                    "Retain the admitted order and its disposition. Use ordinary stop controls.",
                )
                _require(
                    lookup(project, failed_assignment_id)[1] == digest,
                    "standalone_disposition_conflict",
                )
                path = _path(project, failed_assignment_id)
                path.unlink()
                fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(fd)
                finally:
                    os.close(fd)
        except (OSError, sqlite3.Error):
            raise delivery.Hold(
                "missing_history",
                "Reconcile the admitted standalone episode before rollback.",
            ) from None
    return dict(identity=key, digest=digest, revoked=True)


def _pack_revision_only(previous, current):
    key = Path("orchestration/workflow-pack.yml")
    if {
        k for k in previous.keys() | current.keys() if previous.get(k) != current.get(k)
    } != {key}:
        return False
    pattern = rb"(?m)^revision: [0-9a-f]{40}$"
    old, new = previous.get(key, b""), current.get(key, b"")
    return len(re.findall(pattern, old)) == len(
        re.findall(pattern, new)
    ) == 1 and re.sub(pattern, b"", old) == re.sub(pattern, b"", new)


def placement_pin(state, watch, path, original_scope):
    """Recognize the exact reserved IDs after a workflow-only local release.

    No historical authority is used. Only the current foreground parent,
    fresh grant and current policy can reach the existing placement CAS.
    """
    from .project import Project, _read_local

    attempts = state.get("attempts", [])
    if (
        state.get("phase") != "placing"
        or len(attempts) != 1
        or not watch
        or "delivery" in state
        or "recovery" in state
        or not (state.get("correction_proof") or {}).get("standalone_disposition")
        or not watch.get("grant")
        or not watch.get("parent_proof")
        or watch.get("config") != str(path)
    ):
        return None
    attempt = attempts[0]
    correction = attempt.get("correction") or {}
    if (
        not correction.get("explicit")
        or "accepted_id" in attempt
        or "ready_id" in attempt
        or "unissued" in attempt
        or "send_expiry" in attempt
        or "parent_input" in attempt
        or not state.get("correction_message_id")
        or not state.get("correction_order_message_id")
        or state["correction_message_id"] != correction.get("message_id")
        or state["correction_order_message_id"] != correction.get("order_message_id")
    ):
        return None
    project = Project.snapshot_owner(path)
    if (
        not project
        or project.history != path.parent
        or project.selected() != path
        or project.retained(path.name) != path
    ):
        return None
    for prior in project.history.iterdir():
        if (
            prior == path
            or not re.fullmatch(r"[0-9a-f]{64}", prior.name)
            or guidance._hash(dict(watch, config=str(prior)))
            != state.get("watch_intent")
            or original_scope(prior) != state.get("scope")
        ):
            continue
        if project.retained(prior.name) == prior and _pack_revision_only(
            _read_local(prior, None), _read_local(path, None)
        ):
            return prior.name
    return None


def fence(db, goal: str, state: dict, *, project: str, watch: dict | None) -> None:
    """Transaction fence: one immutable disposition admits only one order."""
    disposition = (state.get("correction_proof") or {}).get("standalone_disposition")
    digest = disposition.get("sha256") if isinstance(disposition, dict) else None
    if not digest:
        return
    if state.get("revision") == 1:
        proof = state["correction_proof"]
        record, expected, key = lookup(project, proof["failed_assignment_id"])
        _require(
            expected == digest
            and key == disposition["identity"]
            and record["expires_at"] == disposition["expires_at"]
            and record["goal_id"] == goal,
            "standalone_disposition_mismatch",
        )
        _require(
            watch
            and watch.get("grant")
            and guidance._hash(watch["grant"]) == record["grant_sha256"]
            and watch.get("binding") == record["binding_key"]
            and watch.get("parent") == record["owner"],
            "standalone_stale_authority",
        )
        _require(
            delivery.now()
            < delivery._utc(min(record["expires_at"], record["placement_expires_at"])),
            "standalone_disposition_expired",
        )
    if not db.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
    ).fetchone():
        return
    row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
    if row is not None:
        try:
            current = direct._mapping(
                json.loads(row[0], object_pairs_hook=direct._unique)
            )
        except (TypeError, ValueError):
            raise delivery.Hold(
                "standalone_ambiguous_state",
                "The existing dispatch record is unreadable.",
            ) from None
        proof = (
            current.get("correction_proof")
            if isinstance(current.get("correction_proof"), dict)
            else {}
        )
        existing = proof.get("standalone_disposition")
        if not isinstance(existing, dict) or existing.get("sha256") != digest:
            raise delivery.Hold(
                "standalone_disposition_conflict",
                "This goal already has a different standalone disposition.",
            )
    if db.execute(
        """
        SELECT 1 FROM dispatch WHERE goal<>?
           AND json_extract(body,'$.correction_proof.standalone_disposition.sha256')=?
    """,
        (goal, digest),
    ).fetchone():
        raise delivery.Hold(
            "standalone_disposition_used",
            "Trusted standalone disposition was already used for another order.",
        )

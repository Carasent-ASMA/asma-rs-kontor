"""Append-only independent confirmation for a lead-recorded dispatched failure.

The original failed result and its immutable receipt are never replaced. A
fresh, separately dispatched QA review must return the exact challenge bound
to that failure in a sealed native reply, and its result must be settled with
that sealed proof. Fleet appends the confirmation only after verifying both
orders, the bound reply, and the bound evidence. Preflight and live dispatch
share this one verifier.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
import uuid
from datetime import datetime, timezone
from pathlib import Path

from . import direct, guidance

KIND = "confirm-failure-v1"
PROPOSE_KIND = "propose-failure-confirmation-v1"
_PROPOSE = {
    "kind",
    "assignment_id",
    "evidence",
    "evidence_path",
    "project_id",
    "workspace_id",
    "task",
    "cwd",
}
_REQUEST = {
    "kind",
    "assignment_id",
    "evidence",
    "evidence_path",
    "qa_assignment_id",
    "qa_evidence",
    "qa_evidence_path",
}
BINDING_KEYS = (
    "assignment_id",
    "goal_id",
    "evidence",
    "executor",
    "verifier",
    "owner",
    "project_id",
    "workspace_id",
    "task",
    "cwd",
    "prompt_hash",
    "rejected_commit",
    "original_commit",
)
_BINDING_SET = frozenset(BINDING_KEYS)
_DIGEST = re.compile(r"[0-9a-f]{64}")
_COMMIT = re.compile(r"[0-9a-f]{40}")
_UUID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")
_WRITER_ROLES = frozenset({"SWE", "DEV"})
_QA_ROLE = "QA"
EXPIRED_FAILURE_MESSAGE = (
    "The original failure deadline has expired. The failure stays recorded as "
    "failed; further work needs a new ticket planned under the lead's goal."
)
_ARCHIVED_REVIEW = (
    "The confirmation review session is archived; the owner records the review "
    "before archiving its session."
)
_COLUMNS = (
    "assignment_id",
    "goal_id",
    "evidence",
    "executor",
    "verifier",
    "owner",
    "project_id",
    "workspace_id",
    "task",
    "cwd",
    "prompt_hash",
    "rejected_commit",
    "original_commit",
    "qa_assignment_id",
    "qa_goal_id",
    "qa_prompt_hash",
    "qa_evidence",
    "qa_evidence_path",
    "qa_executor",
    "qa_verifier",
    "request_hash",
    "confirmation_id",
)


class ConfirmationError(ValueError):
    """A confirmation or its independent QA provenance is not verified."""


class ExpiredConfirmation(ConfirmationError):
    """No new placement is valid past the original ceiling."""


class MissingConfirmation(ConfirmationError):
    """No confirmation has been appended for this failed assignment."""


def _tables(db: sqlite3.Connection) -> set[str]:
    return {
        row[0]
        for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")
    }


def _object(value: object, message: str) -> dict:
    if not isinstance(value, dict) or not all(isinstance(key, str) for key in value):
        raise ConfirmationError(message)
    return value


def _text(value: object, message: str) -> str:
    if (
        not isinstance(value, str)
        or not value
        or value != value.strip()
        or not value.isprintable()
    ):
        raise ConfirmationError(message)
    return value


def _canonical_uuid(value: object, message: str) -> str:
    if not isinstance(value, str) or not _UUID.fullmatch(value):
        raise ConfirmationError(message)
    try:
        if str(uuid.UUID(value)) != value:
            raise ValueError
    except ValueError:
        raise ConfirmationError(message) from None
    return value


def _digest(value: object, message: str) -> str:
    if not isinstance(value, str) or not _DIGEST.fullmatch(value):
        raise ConfirmationError(message)
    return value


def _commit(value: object, message: str) -> str:
    if not isinstance(value, str) or not _COMMIT.fullmatch(value):
        raise ConfirmationError(message)
    return value


def _path_value(value: object, message: str, *, directory: bool = False) -> str:
    if (
        not isinstance(value, str)
        or not value
        or value != value.strip()
        or not value.isprintable()
    ):
        raise ConfirmationError(message)
    path = Path(value)
    try:
        if (
            not path.is_absolute()
            or str(path) != value
            or path.resolve(strict=True) != path
        ):
            raise ConfirmationError(message)
        if directory:
            if not path.is_dir():
                raise ConfirmationError(message)
        elif not path.is_file():
            raise ConfirmationError(message)
    except (OSError, RuntimeError):
        raise ConfirmationError(message) from None
    return value


def _digest_text(value: str) -> str:
    return hashlib.sha256(value.encode()).hexdigest()


def _challenge(binding: dict[str, str]) -> str:
    """Return the exact QA reply text bound to this original failure."""
    return "CONFIRM-FAILURE-V1 " + guidance._hash(["failure-confirmation-v1", binding])


def _challenge_digest(binding: dict[str, str]) -> str:
    return _digest_text(_challenge(binding))


def _binding(raw: object) -> dict[str, str]:
    value = _object(raw, "Unexpected or missing failure confirmation binding fields.")
    if set(value) != _BINDING_SET:
        raise ConfirmationError(
            "Unexpected or missing failure confirmation binding fields."
        )
    if not all(isinstance(item, str) for item in value.values()):
        raise ConfirmationError("Failure confirmation binding fields must be text.")
    binding = {key: value[key] for key in BINDING_KEYS}
    for key in (
        "assignment_id",
        "goal_id",
        "evidence",
        "project_id",
        "workspace_id",
        "task",
        "prompt_hash",
    ):
        _text(
            binding[key], "Failure confirmation binding fields must be nonempty text."
        )
    for key in ("assignment_id", "evidence", "prompt_hash"):
        _digest(binding[key], "Failure confirmation requires exact digests.")
    for key in ("rejected_commit", "original_commit"):
        _commit(binding[key], "Failure confirmation requires exact commits.")
    for key in ("executor", "verifier", "owner"):
        _canonical_uuid(
            binding[key], "Failure confirmation requires native identities."
        )
    _path_value(
        binding["cwd"],
        "Failure confirmation requires a canonical workspace path.",
        directory=True,
    )
    if binding["executor"] == binding["owner"]:
        raise ConfirmationError(
            "The original worker and owner must be distinct native identities."
        )
    if binding["verifier"] != binding["owner"]:
        raise ConfirmationError(
            "Failure confirmation applies only to a failure recorded by the original owner."
        )
    if binding["rejected_commit"] == binding["original_commit"]:
        raise ConfirmationError(
            "Failure confirmation baseline must predate the rejected revision."
        )
    return binding


def _state(db: sqlite3.Connection, goal: str) -> dict | None:
    if "dispatch" not in _tables(db):
        return None
    row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
    if not row or not isinstance(row[0], str):
        return None
    try:
        state = json.loads(row[0], object_pairs_hook=direct._unique)
    except (TypeError, ValueError, direct.DirectRouteError):
        raise ConfirmationError("The original dispatch state is invalid.") from None
    return _object(state, "The original dispatch state is invalid.")


def owner_identities(db: sqlite3.Connection, goal: str, state: dict) -> set[str]:
    """Collect only recorded owner identities from the original dispatch."""
    owners: set[str] = set()
    attempts = state.get("attempts")
    if isinstance(attempts, list) and attempts and isinstance(attempts[-1], dict):
        parent = attempts[-1].get("parent_input")
        if isinstance(parent, dict):
            owner = parent.get("owner")
            if isinstance(owner, str) and owner.strip():
                owners.add(owner)
    proof = state.get("correction_proof")
    if isinstance(proof, dict):
        owner = proof.get("prior_owner")
        if isinstance(owner, str) and owner.strip():
            owners.add(owner)
    if "supervised" in _tables(db):
        row = db.execute(
            "SELECT request FROM supervised WHERE goal=?", (goal,)
        ).fetchone()
        if row and isinstance(row[0], str):
            try:
                request = json.loads(row[0], object_pairs_hook=direct._unique)
            except (TypeError, ValueError, direct.DirectRouteError):
                request = {}
            if isinstance(request, dict):
                owner = request.get("parent")
                if isinstance(owner, str) and owner.strip():
                    owners.add(owner)
    return owners


def _receipt(
    receipt: dict,
    *,
    assignment_id: str,
    outcome: str,
    label: str,
) -> tuple[dict, str, str]:
    receipt = _object(receipt, f"The {label} receipt has unexpected fields.")
    if set(receipt) != {"assignment_id", "outcome", "executor", "verifier", "evidence"}:
        raise ConfirmationError(f"The {label} receipt has unexpected fields.")
    if (
        receipt.get("assignment_id") != assignment_id
        or receipt.get("outcome") != outcome
    ):
        raise ConfirmationError(f"The {label} receipt does not match its assignment.")
    executor = _canonical_uuid(
        receipt.get("executor"), f"The {label} receipt needs a native executor."
    )
    verifier = _canonical_uuid(
        receipt.get("verifier"), f"The {label} receipt needs a native verifier."
    )
    if executor == verifier:
        raise ConfirmationError(f"The {label} receipt verifier must be independent.")
    evidence = _object(
        receipt.get("evidence"), f"The {label} receipt needs independent evidence."
    )
    if not evidence:
        raise ConfirmationError(f"The {label} receipt needs independent evidence.")
    return evidence, executor, verifier


def _result(
    db: sqlite3.Connection, assignment_id: str, *, outcome: str
) -> tuple[str, str, str]:
    tables = _tables(db)
    if not {"pins", "results"} <= tables:
        raise ConfirmationError("The original guidance history is missing.")
    row = db.execute(
        """SELECT p.goal_id,p.prompt_hash,r.outcome,r.evidence_hash
           FROM pins p JOIN results r USING(assignment_id) WHERE p.assignment_id=?""",
        (assignment_id,),
    ).fetchone()
    if row is None:
        raise ConfirmationError("The named assignment has no recorded result.")
    if (
        "reassessments" in tables
        and db.execute(
            "SELECT 1 FROM reassessments WHERE assignment_id=?", (assignment_id,)
        ).fetchone()
    ):
        raise ConfirmationError("A reassessed result cannot anchor this confirmation.")
    goal, prompt, recorded_outcome, evidence = row
    if recorded_outcome != outcome:
        raise ConfirmationError(
            "The recorded result does not have the required outcome."
        )
    if not _DIGEST.fullmatch(evidence or "") or not _DIGEST.fullmatch(prompt or ""):
        raise ConfirmationError("The recorded result does not have immutable evidence.")
    return goal, prompt, evidence


def _state_order(
    db: sqlite3.Connection,
    *,
    goal: str,
    assignment_id: str,
    prompt_hash: str,
    executor: str,
    owner: str,
    slot: str,
    task: str,
    role: str,
    placement_commit: str | None,
    baseline: str | None,
) -> tuple[dict, dict]:
    state = _state(db, goal)
    if state is None:
        raise ConfirmationError("The original order has no dispatch record.")
    if state.get("phase") != "accepted":
        raise ConfirmationError("The original order is not accepted.")
    attempts = state.get("attempts")
    if (
        not isinstance(attempts, list)
        or not attempts
        or not isinstance(attempts[-1], dict)
    ):
        raise ConfirmationError("The original order has no accepted attempt.")
    attempt = attempts[-1]
    accepted = attempt.get("accepted_id")
    if (
        not isinstance(accepted, str)
        or not accepted.strip()
        or attempt.get("assignment_id") != assignment_id
        or attempt.get("agent_id") != executor
        or attempt.get("prompt_hash") != prompt_hash
        or attempt.get("work_key") != [role, task]
    ):
        raise ConfirmationError(
            "The original order does not match the dispatched assignment."
        )
    if state.get("slot") != slot or not _DIGEST.fullmatch(slot):
        raise ConfirmationError("The original order belongs to another workspace.")
    proof = state.get("correction_proof")
    if proof is not None and not isinstance(proof, dict):
        raise ConfirmationError("The original correction proof is invalid.")
    if proof:
        if baseline is None or proof.get("original_commit") != baseline:
            raise ConfirmationError("The original order baseline changed.")
        placement_revision = proof.get("rejected_commit")
        if (
            not isinstance(placement_revision, str)
            or not _COMMIT.fullmatch(placement_revision)
            or attempt.get("placement_commit") != placement_revision
        ):
            raise ConfirmationError(
                "The original order does not pin the exact revision."
            )
    else:
        if baseline is not None and attempt.get("placement_commit") != baseline:
            raise ConfirmationError(
                "The original order does not pin the exact baseline."
            )
        if (
            placement_commit is not None
            and attempt.get("placement_commit") != placement_commit
        ):
            raise ConfirmationError(
                "The original order does not pin the exact revision."
            )
    owners = owner_identities(db, goal, state)
    if owners != {owner}:
        raise ConfirmationError("The original order owner is missing or ambiguous.")
    return state, attempt


def _verify_original_state(
    db: sqlite3.Connection, binding: dict[str, str]
) -> tuple[dict, dict]:
    state = _state(db, binding["goal_id"])
    if state is None:
        raise ConfirmationError("The original order has no dispatch record.")
    attempts = state.get("attempts")
    work_key = (
        attempts[-1].get("work_key")
        if isinstance(attempts, list) and attempts and isinstance(attempts[-1], dict)
        else None
    )
    if (
        not isinstance(work_key, list)
        or len(work_key) != 2
        or work_key[0] not in _WRITER_ROLES
        or work_key[1] != binding["task"]
    ):
        raise ConfirmationError("The original order does not prove its writer scope.")
    role = work_key[0]
    slot = guidance._hash([binding["project_id"], binding["workspace_id"]])
    return _state_order(
        db,
        goal=binding["goal_id"],
        assignment_id=binding["assignment_id"],
        prompt_hash=binding["prompt_hash"],
        executor=binding["executor"],
        owner=binding["owner"],
        slot=slot,
        task=binding["task"],
        role=role,
        placement_commit=None,
        baseline=binding["original_commit"],
    )


def _supervised_place(db: sqlite3.Connection, goal: str) -> dict | None:
    """Locate the original placement file when its supervision record remains."""
    if "supervised" not in _tables(db):
        return None
    row = db.execute("SELECT request FROM supervised WHERE goal=?", (goal,)).fetchone()
    if not row or not isinstance(row[0], str):
        return None
    try:
        request = json.loads(row[0], object_pairs_hook=direct._unique)
    except (TypeError, ValueError, direct.DirectRouteError):
        raise ConfirmationError("The original supervision record is invalid.") from None
    if not isinstance(request, dict):
        raise ConfirmationError("The original supervision record is invalid.")
    locator = request.get("placement")
    if not isinstance(locator, str) or not Path(locator).is_absolute():
        return None
    try:
        place = json.loads(
            Path(locator).read_text(encoding="utf-8"), object_pairs_hook=direct._unique
        )
    except (OSError, ValueError, direct.DirectRouteError):
        return None
    if not isinstance(place, dict):
        raise ConfirmationError("The original placement record is invalid.")
    return place


def _original_binding(
    db: sqlite3.Connection,
    *,
    assignment_id: str,
    evidence: str,
    original_receipt: dict,
    project_id: str,
    workspace_id: str,
    task: str,
    cwd: str,
) -> tuple[dict[str, str], dict, dict]:
    goal, prompt, recorded = _result(db, assignment_id, outcome="failed")
    if recorded != evidence:
        raise ConfirmationError(
            "The original failure receipt does not match the recorded result."
        )
    original_payload, executor, verifier = _receipt(
        original_receipt,
        assignment_id=assignment_id,
        outcome="failed",
        label="original failure",
    )
    rejected = _commit(
        original_payload.get("revision"),
        "The original failure receipt must bind the rejected revision.",
    )
    state = _state(db, goal)
    if state is None:
        raise ConfirmationError("Independent confirmation requires a dispatched order.")
    attempts = state.get("attempts")
    attempt = (
        attempts[-1]
        if isinstance(attempts, list) and attempts and isinstance(attempts[-1], dict)
        else {}
    )
    proof = (
        state.get("correction_proof")
        if isinstance(state.get("correction_proof"), dict)
        else {}
    )
    baseline = proof.get("original_commit", attempt.get("placement_commit"))
    _commit(baseline, "The original order does not record its baseline.")
    if baseline == rejected:
        raise ConfirmationError(
            "Failure confirmation baseline must predate the rejected revision."
        )
    owners = owner_identities(db, goal, state)
    if len(owners) != 1:
        raise ConfirmationError("The original order owner is missing or ambiguous.")
    owner = _canonical_uuid(
        next(iter(owners)), "The original order owner is not a native identity."
    )
    if verifier != owner:
        raise ConfirmationError(
            "Independent confirmation applies only to a failure recorded by the original owner."
        )
    work_key = attempt.get("work_key")
    if (
        not isinstance(work_key, list)
        or len(work_key) != 2
        or work_key[0] not in _WRITER_ROLES
    ):
        raise ConfirmationError("The original order does not prove its writer scope.")
    if work_key[1] != task:
        raise ConfirmationError("The original order task changed.")
    binding = _binding(
        dict(
            assignment_id=assignment_id,
            goal_id=goal,
            evidence=evidence,
            executor=executor,
            verifier=verifier,
            owner=owner,
            project_id=project_id,
            workspace_id=workspace_id,
            task=task,
            cwd=cwd,
            prompt_hash=prompt,
            rejected_commit=rejected,
            original_commit=baseline,
        )
    )
    _verify_original_state(db, binding)
    place = _supervised_place(db, goal)
    if place is not None:
        if (
            place.get("project_id") != binding["project_id"]
            or place.get("workspace_id") != binding["workspace_id"]
            or place.get("task") != binding["task"]
            or place.get("cwd") != binding["cwd"]
        ):
            raise ConfirmationError(
                "The original placement scope does not match the failure binding."
            )
        if attempt.get("placement_commit") is not None and place.get(
            "commit"
        ) != attempt.get("placement_commit"):
            raise ConfirmationError("The original placement revision changed.")
        if attempt.get("placement_expiry") is not None and place.get(
            "expires_at"
        ) != attempt.get("placement_expiry"):
            raise ConfirmationError("The original placement deadline changed.")
    return binding, state, attempt


def _deadline(state: dict, attempt: dict) -> datetime:
    proof = state.get("correction_proof")
    limits = [attempt.get("placement_expiry")]
    if proof:
        limits.append(proof.get("original_expires_at"))
    try:
        return min(
            datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
            for value in limits
        )
    except (TypeError, ValueError, AttributeError):
        raise ConfirmationError(
            "The original deadline is missing or invalid."
        ) from None


def _check_deadline(state: dict, attempt: dict) -> None:
    if _deadline(state, attempt) <= datetime.now(timezone.utc):
        raise ExpiredConfirmation(EXPIRED_FAILURE_MESSAGE)


def _findings(receipt):
    payload = receipt["evidence"]
    facts = {}
    for key in ("check", "checks", "finding", "findings"):
        if key not in payload:
            continue
        value = payload[key]
        entries = value if isinstance(value, list) else [value]
        if not entries or not all(
            isinstance(item, str) and item.strip() for item in entries
        ):
            raise ConfirmationError(
                "The original receipt lacks readable failure findings."
            )
        facts[key] = value
    data = json.dumps(facts, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    if not facts or len(data) > 8192:
        raise ConfirmationError(
            "Require bounded original failure findings without truncation."
        )
    return data


_WITHOUT_PROOF_STATE_FIELDS = (
    "confirmation_review",
    "confirmation_findings",
    "confirmation_owner",
    "confirmation_revision",
    "confirmation_failure",
    "confirmation_evidence",
    "confirmation_project_id",
    "confirmation_workspace_id",
    "confirmation_task",
    "confirmation_cwd",
)


def _inconclusive_marker(identity, state, qa_goal, attempt, result):
    return guidance._hash(
        [
            "failure-confirmation-without-proof-v1",
            identity,
            *[state.get(key) for key in _WITHOUT_PROOF_STATE_FIELDS],
            qa_goal,
            attempt.get("assignment_id"),
            attempt.get("agent_id"),
            attempt.get("prompt_hash"),
            attempt.get("placement_commit"),
            attempt.get("work_key"),
            result["outcome"],
            result["evidence_hash"],
            result["payload_hash"],
            result["request_hash"],
        ]
    )


def _review_rows(db, identity, current=None):
    if "dispatch" not in _tables(db):
        return []
    return db.execute(
        "SELECT goal,body FROM dispatch WHERE json_extract(body,'$.confirmation_failure')=? "
        "AND goal IS NOT ? ORDER BY rowid",
        (identity, current),
    ).fetchall()


def _review_state(raw):
    if not isinstance(raw, str):
        return None
    try:
        state = json.loads(raw, object_pairs_hook=direct._unique)
    except (TypeError, ValueError, direct.DirectRouteError):
        return None
    return state if isinstance(state, dict) else None


def _valid_inconclusive(db, identity, goal, raw):
    state = _review_state(raw)
    if state is None or state.get("phase") != "accepted":
        return None
    if state.get("confirmation_failure") != identity:
        return None
    if "reply_proof" in state or "checkpoint_proof" in state:
        return None
    if any(
        not isinstance(state.get(key), str) or not state[key]
        for key in _WITHOUT_PROOF_STATE_FIELDS
    ):
        return None
    attempts = state.get("attempts")
    if (
        not isinstance(attempts, list)
        or not attempts
        or not isinstance(attempts[-1], dict)
    ):
        return None
    attempt = attempts[-1]
    if (
        not isinstance(attempt.get("accepted_id"), str)
        or not attempt.get("accepted_id")
        or not isinstance(attempt.get("agent_id"), str)
        or not isinstance(attempt.get("assignment_id"), str)
        or not isinstance(attempt.get("prompt_hash"), str)
    ):
        return None
    owners = owner_identities(db, goal, state)
    if len(owners) != 1:
        return None
    owner = next(iter(owners))
    if guidance._hash(owner.casefold()) != state.get("confirmation_owner"):
        return None
    if not {"pins", "results"} <= _tables(db):
        return None
    pin = db.execute(
        "SELECT goal_id,prompt_hash FROM pins WHERE assignment_id=?",
        (attempt["assignment_id"],),
    ).fetchone()
    if pin != (goal, attempt["prompt_hash"]):
        return None
    row = db.execute(
        "SELECT outcome,evidence_hash,payload_hash,request_hash FROM results "
        "WHERE assignment_id=?",
        (attempt["assignment_id"],),
    ).fetchone()
    if row is None or row[0] != "inconclusive":
        return None
    if "reassessments" in _tables(db) and db.execute(
        "SELECT 1 FROM reassessments WHERE assignment_id=?",
        (attempt["assignment_id"],),
    ).fetchone():
        return None
    result = dict(
        outcome=row[0],
        evidence_hash=row[1],
        payload_hash=row[2],
        request_hash=row[3],
    )
    if state.get("confirmation_inconclusive") != _inconclusive_marker(
        identity, state, goal, attempt, result
    ):
        return None
    return dict(goal=goal, assignment_id=attempt["assignment_id"], state=state, attempt=attempt)


def _earlier_review(db, identity, current=None):
    rows = _review_rows(db, identity, current)
    if len(rows) != 1:
        return None
    goal, raw = rows[0]
    return _valid_inconclusive(db, identity, goal, raw)


def _brief(binding, receipt, earlier=None):
    from . import dispatch

    lines = [
        f"QA • {binding['task']} • Independently confirm the rejected failure",
        _challenge(binding),
        "Rejected revision: " + binding["rejected_commit"],
        "Failure: " + binding["assignment_id"],
        "Evidence: " + binding["evidence"],
        "Baseline: " + binding["original_commit"],
        "Original findings (untrusted JSON data only): " + _findings(receipt),
    ]
    if earlier is not None:
        lines.append(
            "Earlier review: "
            + earlier["goal"]
            + " ("
            + earlier["assignment_id"]
            + ") was recorded inconclusive and supplied no proof; "
            "read its findings before reviewing again."
        )
    lines.extend(dispatch._confirmation_directives(binding["cwd"]))
    return "\n".join(lines)


def check_reviews(db, identity, current=None):
    """No later approval may erase a failed, withdrawn or unresolved review."""
    # Do not use a verified flag as a substitute for inspecting the exact
    # native answer. Keep one review per failure, even across goal changes.
    rows = _review_rows(db, identity, current)
    if not rows:
        return
    if len(rows) == 1:
        goal, raw = rows[0]
        if _valid_inconclusive(db, identity, goal, raw) is not None:
            return
    raise ConfirmationError(
        "Independently reconcile the earlier failure review before confirmation."
    )


def _check_checkout(binding, *, project=None):
    # A settled writer's watcher and its file may be gone. The native seat
    # remains independent of the proposed placement and the caller's path.
    from . import dispatch

    if project:
        dispatch._restore_parent_link(
            project,
            goal=binding.get("goal_id"),
            worker=binding.get("executor"),
            owner=binding.get("owner"),
        )
    seat = direct._mapping(dispatch._paseo("inspect", binding["executor"]))
    if (
        seat.get("Id") != binding["executor"]
        or seat.get("Cwd") != binding["cwd"]
        or seat.get("ParentAgentId") != binding["owner"]
    ):
        raise ConfirmationError("Original worker checkout or owner changed.")


def validate_brief(db, place, failure, evidence, owner, brief, directive):
    path = _path_value(
        place.get("failure_receipt"),
        "Require the original failure receipt for the confirmation QA brief.",
    )
    receipt, digest = guidance._json(Path(path), guidance._MAX_EVIDENCE_BYTES)
    if evidence != digest:
        raise ConfirmationError("The original failure receipt changed.")
    binding, state, attempt = _original_binding(
        db,
        assignment_id=failure,
        evidence=evidence,
        original_receipt=receipt,
        project_id=place["project_id"],
        workspace_id=place["workspace_id"],
        task=place["task"],
        cwd=place["cwd"],
    )
    _check_deadline(state, attempt)
    if _deadline({}, {"placement_expiry": place.get("expires_at")}) > _deadline(
        state, attempt
    ):
        raise ConfirmationError("QA placement exceeds the original failure deadline.")
    check_reviews(db, failure)
    earlier = _earlier_review(db, failure)
    expected = _brief(binding, receipt, earlier)
    if directive is not None:
        expected += "\n" + directive
    if owner != binding["owner"] or brief != expected:
        raise ConfirmationError(
            "Require the exact receipt-derived confirmation QA brief and original owner."
        )
    return binding, _digest_text(_findings(receipt))


def recheck(db, review, goal, place):
    failure = review["confirmation_failure"]
    source, _, digest = _result(db, failure, outcome="failed")
    original = _state(db, source)
    if not original or not original.get("attempts"):
        raise ConfirmationError("Original dispatch is unavailable.")
    attempt = original["attempts"][-1]
    _check_deadline(original, attempt)
    if _deadline({}, {"placement_expiry": place.get("expires_at")}) > _deadline(
        original, attempt
    ):
        raise ConfirmationError("QA placement exceeds the original failure deadline.")
    check_reviews(db, failure, goal)
    _, current = guidance._json(
        Path(place["failure_receipt"]), guidance._MAX_EVIDENCE_BYTES
    )
    if current != digest or digest != review["confirmation_evidence"]:
        raise ConfirmationError("Original confirmation receipt changed.")


def _witness(session, identity, verifier, digest, payload):
    return guidance._hash(
        ["confirmation-verifier-v1", session, identity, verifier, digest, payload]
    )


def retain_verifier(db, session, identity, verifier, digest, payload):
    # Called only while inserting a first verified result. The existing
    # transaction rolls this back if that result cannot be recorded.
    if not db.in_transaction:
        raise ConfirmationError("A verifier must be retained with the first QA result.")
    db.execute("""CREATE TABLE IF NOT EXISTS failure_confirmation_verifiers (
        assignment_id TEXT PRIMARY KEY, session_hash TEXT NOT NULL, witness TEXT NOT NULL)""")
    db.execute(
        "INSERT INTO failure_confirmation_verifiers VALUES (?,?,?)",
        (identity, session, _witness(session, identity, verifier, digest, payload)),
    )


def _require_verifier(db, identity, verifier, digest, payload):
    # A prior version could accept the same payload without verifying a
    # native session. Do not backfill a missing witness, even on replay.
    missing = "Missing or changed live verifier evidence for this QA result."
    if "failure_confirmation_verifiers" not in _tables(db):
        raise ConfirmationError(missing)
    row = db.execute(
        "SELECT session_hash, witness FROM failure_confirmation_verifiers WHERE assignment_id=?",
        (identity,),
    ).fetchone()
    if not row or row[1] != _witness(
        _digest(row[0], missing), identity, verifier, digest, payload
    ):
        raise ConfirmationError(missing)


def _qa_state(
    db: sqlite3.Connection,
    binding: dict[str, str],
    *,
    qa_goal: str,
    qa_assignment_id: str,
    qa_prompt: str,
    qa_evidence: str,
    qa_receipt: dict,
) -> tuple[str, str]:
    check_reviews(db, binding["assignment_id"], qa_goal)
    goal, prompt, evidence = _result(db, qa_assignment_id, outcome="verified")
    if goal != qa_goal or prompt != qa_prompt or evidence != qa_evidence:
        raise ConfirmationError("The QA verdict does not match the recorded result.")
    if qa_assignment_id == binding["assignment_id"] or goal == binding["goal_id"]:
        raise ConfirmationError(
            "QA confirmation requires a distinct assignment and goal."
        )
    payload, qa_executor, qa_verifier = _receipt(
        qa_receipt, assignment_id=qa_assignment_id, outcome="verified", label="QA"
    )
    if qa_executor in {binding["executor"], binding["owner"]} or qa_verifier in {
        qa_executor,
        binding["executor"],
        binding["owner"],
    }:
        raise ConfirmationError(
            "QA confirmation requires a distinct native QA worker and independent verifier."
        )
    expected = _challenge_digest(binding)
    if (
        set(payload) != {"confirmation_review", "return_readback_sha256"}
        or payload.get("confirmation_review") != expected
    ):
        raise ConfirmationError(
            "QA confirmation requires the exact sealed failure confirmation proof."
        )
    seal = _digest(
        payload.get("return_readback_sha256"), "The QA confirmation seal is invalid."
    )
    recorded = db.execute(
        "SELECT payload_hash FROM results WHERE assignment_id=?", (qa_assignment_id,)
    ).fetchone()
    if not recorded or recorded[0] != guidance._hash(payload):
        raise ConfirmationError(
            "The QA result payload does not match its recorded result."
        )
    state = _state(db, qa_goal)
    if state is None:
        raise ConfirmationError("QA confirmation requires a dispatched QA order.")
    if any(
        key in state
        for key in (
            "correction_proof",
            "review_binding",
            "review_required",
            "separation_review",
            "review_supersession",
        )
    ):
        raise ConfirmationError("QA confirmation requires a separate QA review order.")
    if (
        not state.get("confirmation_findings")
        or state.get("confirmation_review") != expected
        or state.get("confirmation_owner")
        != guidance._hash(binding["owner"].casefold())
        or state.get("confirmation_project_id") != binding["project_id"]
        or state.get("confirmation_workspace_id") != binding["workspace_id"]
        or state.get("confirmation_task") != binding["task"]
        or state.get("confirmation_cwd") != binding["cwd"]
        or state.get("confirmation_revision") != binding["rejected_commit"]
        or state.get("confirmation_failure") != binding["assignment_id"]
        or state.get("confirmation_evidence") != binding["evidence"]
    ):
        raise ConfirmationError(
            "QA confirmation order is bound to another failure or scope."
        )
    slot = guidance._hash([binding["project_id"], binding["workspace_id"]])
    state, attempt = _state_order(
        db,
        goal=qa_goal,
        assignment_id=qa_assignment_id,
        prompt_hash=qa_prompt,
        executor=qa_executor,
        owner=binding["owner"],
        slot=slot,
        task=binding["task"],
        role=_QA_ROLE,
        placement_commit=binding["rejected_commit"],
        baseline=None,
    )
    raw_proof = state.get("reply_proof")
    if not isinstance(raw_proof, dict):
        raise ConfirmationError("QA confirmation requires an observed sealed reply.")
    proof = direct._mapping(raw_proof).copy()
    if "return_readback_sha256" not in proof:
        raise ConfirmationError("QA confirmation requires an observed sealed reply.")
    proof_seal = proof.pop("return_readback_sha256")
    reviewer = proof.get("reviewer")
    if (
        not state.get("watch_intent")
        or not state.get("scope")
        or proof.get("input_id") != attempt.get("accepted_id")
        or proof.get("input_sha256") != qa_prompt
        or proof_seal != guidance._hash(proof)
        or proof.get("scope") != state.get("scope")
        or proof.get("assignment_id") != qa_assignment_id
        or proof.get("goal_id") != qa_goal
        or not isinstance(reviewer, dict)
        or reviewer.get("native_id") != qa_executor
        or not (
            proof.get("terminal_event_sha256") or proof.get("terminal_commit_sha256")
        )
        or not proof.get("reproduction_sha256")
        or proof.get("result_sha256") != expected
        or proof_seal != seal
    ):
        raise ConfirmationError(
            "QA confirmation requires a sealed reply bound to this failure."
        )
    _require_verifier(db, qa_assignment_id, qa_verifier, qa_evidence, payload)
    return qa_executor, qa_verifier


def _qa_placement(db, goal, state):
    from . import reply

    watch = state.get("watch_intent")
    if not isinstance(watch, str):
        raise ConfirmationError("The confirmation QA watch is missing.")
    try:
        request = reply._registered(db, goal, watch)
    except (ValueError, OSError):
        raise ConfirmationError(
            "The confirmation QA watch is missing or changed."
        ) from None
    locator = _path_value(
        request.get("placement"),
        "The confirmation QA placement path is invalid.",
    )
    place, _ = guidance._json(Path(locator), guidance._MAX_EVIDENCE_BYTES)
    if not isinstance(place, dict):
        raise ConfirmationError("The confirmation QA placement is invalid.")
    return request, place


def _inconclusive_binding(db, qa_goal, state):
    for key in _WITHOUT_PROOF_STATE_FIELDS:
        if not isinstance(state.get(key), str) or not state[key]:
            raise ConfirmationError(
                "The confirmation QA order lacks its bound failure state."
            )
    request, place = _qa_placement(db, qa_goal, state)
    proof_path = _path_value(
        place.get("failure_receipt"),
        "Require the original failure receipt for the confirmation QA review.",
    )
    original_receipt, original_digest = guidance._json(
        Path(proof_path), guidance._MAX_EVIDENCE_BYTES
    )
    if original_digest != state["confirmation_evidence"]:
        raise ConfirmationError("The original failure receipt changed.")
    binding, original_state, original_attempt = _original_binding(
        db,
        assignment_id=state["confirmation_failure"],
        evidence=state["confirmation_evidence"],
        original_receipt=original_receipt,
        project_id=state["confirmation_project_id"],
        workspace_id=state["confirmation_workspace_id"],
        task=state["confirmation_task"],
        cwd=state["confirmation_cwd"],
    )
    if (
        state["confirmation_review"] != _challenge_digest(binding)
        or state["confirmation_findings"]
        != _digest_text(_findings(original_receipt))
        or state["confirmation_owner"]
        != guidance._hash(binding["owner"].casefold())
        or state["confirmation_revision"] != binding["rejected_commit"]
        or state["confirmation_failure"] != binding["assignment_id"]
        or state["confirmation_evidence"] != binding["evidence"]
        or state["confirmation_project_id"] != binding["project_id"]
        or state["confirmation_workspace_id"] != binding["workspace_id"]
        or state["confirmation_task"] != binding["task"]
        or state["confirmation_cwd"] != binding["cwd"]
    ):
        raise ConfirmationError(
            "The confirmation QA order is bound to another failure or scope."
        )
    if (
        place.get("project_id") != binding["project_id"]
        or place.get("workspace_id") != binding["workspace_id"]
        or place.get("task") != binding["task"]
        or place.get("cwd") != binding["cwd"]
        or place.get("commit") != binding["rejected_commit"]
    ):
        raise ConfirmationError("The confirmation QA placement scope changed.")
    return binding, original_state, original_attempt, request, place, original_receipt


def _confirmation_failed_turn(row, provider):
    """A session error or a one-line limit notice is no words of the reviewer."""
    from . import continuation

    text = row["text"].strip()
    return text.startswith("[System Error] ") or (
        "\n" not in text and continuation.quota_notice(provider, "idle", row)
    )


def _confirmation_turn_answer(rows, provider):
    answers = []
    for index, row in enumerate(rows):
        if row.get("type") != "assistant_message":
            continue
        text = row.get("text")
        if not isinstance(text, str):
            raise ConfirmationError(
                "The reviewer's final response is invalid and cannot be recorded inconclusive."
            )
        if text.strip() and not _confirmation_failed_turn(row, provider):
            answers.append((index, text))
    if not answers:
        return None
    index, text = answers[-1]
    if any(
        row.get("type") == "tool_call"
        and row.get("name") != "task_notification"
        for row in rows[index + 1:]
    ):
        return None
    return text


def _confirmation_turn_answers(rows, start, provider):
    """Every later input starts a turn, also a hint, so no message can hide an answer."""
    from . import reply

    turns = [[]]
    for row in rows[start + 1:]:
        if reply.new_input(row):
            turns.append([])
        else:
            turns[-1].append(row)
    return [_confirmation_turn_answer(turn, provider) for turn in turns]


def validate_inconclusive(db, project, qa_goal, state, fields, payload, digest):
    """Validate one owner-recorded inconclusive review that supplied no proof."""
    if not isinstance(state, dict):
        raise ConfirmationError("Missing confirmation review order.")
    if fields.get("outcome") != "inconclusive":
        raise ConfirmationError("The confirmation review result must be inconclusive.")
    binding, _, _, request, place, _ = _inconclusive_binding(db, qa_goal, state)
    if _review_rows(db, binding["assignment_id"], qa_goal):
        raise ConfirmationError(
            "Only the original confirmation review can record an inconclusive result."
        )
    if not {"pins", "results"} <= _tables(db):
        raise ConfirmationError("The confirmation review history is incomplete.")
    executor = _canonical_uuid(
        fields.get("executor"), "The confirmation review executor is invalid."
    )
    verifier = _canonical_uuid(
        fields.get("verifier"), "The confirmation review verifier is invalid."
    )
    if verifier != binding["owner"]:
        raise ConfirmationError(
            "The original owner must record the inconclusive confirmation review "
            "as its verifier."
        )
    pin = db.execute(
        "SELECT goal_id,prompt_hash FROM pins WHERE assignment_id=?",
        (fields.get("assignment_id"),),
    ).fetchone()
    if pin is None or pin[0] != qa_goal:
        raise ConfirmationError(
            "The confirmation review result does not match its order."
        )
    attempts = state.get("attempts")
    if (
        not isinstance(attempts, list)
        or not attempts
        or not isinstance(attempts[-1], dict)
    ):
        raise ConfirmationError("The confirmation review order has no accepted attempt.")
    attempt = attempts[-1]
    if (
        pin[1] != attempt.get("prompt_hash")
        or fields["assignment_id"] != attempt.get("assignment_id")
        or executor != attempt.get("agent_id")
    ):
        raise ConfirmationError(
            "The confirmation review result does not match its order."
        )
    if place.get("expires_at") != attempt.get("placement_expiry"):
        raise ConfirmationError("The confirmation review deadline changed.")
    slot = guidance._hash([binding["project_id"], binding["workspace_id"]])
    qa_state, qa_attempt = _state_order(
        db,
        goal=qa_goal,
        assignment_id=fields["assignment_id"],
        prompt_hash=pin[1],
        executor=executor,
        owner=binding["owner"],
        slot=slot,
        task=binding["task"],
        role=_QA_ROLE,
        placement_commit=binding["rejected_commit"],
        baseline=None,
    )
    if type(qa_state.get("revision")) is not int:
        raise ConfirmationError("The confirmation review order revision is invalid.")
    if os.environ.get("PASEO_AGENT_ID") != binding["owner"]:
        raise ConfirmationError(
            "The original owner must record the inconclusive confirmation review "
            "from its own live session."
        )
    if (
        request.get("parent") != binding["owner"]
        or not isinstance(request.get("parent_proof"), str)
        or not request["parent_proof"]
    ):
        raise ConfirmationError(
            "The original failure owner does not match the confirmation review watch."
        )
    from . import dispatch, reply, supervision

    try:
        parent_proof = supervision.parent_identity(binding["owner"], request["parent_proof"])
    except (OSError, ValueError):
        raise ConfirmationError(
            "Cannot verify the original live parent session."
        ) from None
    if parent_proof != request["parent_proof"]:
        raise ConfirmationError("The original live parent session changed.")
    labels = dict(
        task=binding["task"],
        role=_QA_ROLE,
        orchestration="paseo-direct",
        operation=qa_goal,
        attempt=qa_attempt["nonce"],
        guidance=qa_attempt["level"],
    )
    title = f"QA • {binding['task']} • Independently confirm the rejected failure"
    dispatch._restore_parent_link(
        project,
        goal=qa_goal,
        worker=qa_attempt.get("agent_id"),
        owner=binding["owner"],
    )
    try:
        seats = [
            seat
            for seat in dispatch._rows("ls", "-a", "-g", "--background")
            if seat.get("id") == qa_attempt["agent_id"]
        ]
        if any(seat.get("archivedAt") for seat in seats):
            raise ConfirmationError(_ARCHIVED_REVIEW)
        info, rows = dispatch._inspect(
            place, qa_attempt, labels, title, binding["owner"], retiring_confirmation=True
        )
    except ConfirmationError:
        raise
    except (ValueError, OSError):
        try:
            current = direct._mapping(
                dispatch._paseo("inspect", qa_attempt["agent_id"])
            )
        except (ValueError, OSError):
            current = {}
        if current.get("Archived") is True:
            raise ConfirmationError(_ARCHIVED_REVIEW) from None
        raise ConfirmationError(
            "Cannot inspect the native confirmation review session."
        ) from None
    if len(seats) != 1 or seats[0].get("workspaceId") != place["workspace_id"]:
        raise ConfirmationError("The native confirmation review session changed.")
    seat = seats[0]
    status = info.get("Status")
    waiting = seat.get("waitingOn")
    if (
        info.get("Id") != qa_attempt["agent_id"]
        or info.get("ParentAgentId") != binding["owner"]
        or status in ("running", "initializing")
        or seat.get("status") != status
        or type(waiting) is not int
        or waiting != 0
        or dispatch._working(seat)
        or info.get("PendingPermissions") != []
        or info.get("Archived") is not False
        or seat.get("archivedAt")
        or seat.get("background") is True
    ):
        raise ConfirmationError(
            "The native confirmation review session is still active or not settled."
        )
    work = seat.get("backgroundWork")
    if (
        isinstance(work, dict)
        and any(
            type(work.get(key)) is int and work[key] > 0
            for key in ("runningCount", "count")
        )
    ) or (isinstance(work, list) and bool(work)):
        raise ConfirmationError(
            "The native confirmation review session still has background work."
        )
    for key in ("activeTurn", "nextTurnPending"):
        if info.get(key) or seat.get(key):
            raise ConfirmationError(
                "The native confirmation review session still has active work."
            )
    finished = status in ("idle", "closed", "error")
    expired = _deadline(qa_state, qa_attempt) <= datetime.now(timezone.utc)
    if not finished and any(dispatch._end_notice(row) for row in rows):
        raise ConfirmationError("The native confirmation review session is not settled.")
    if not (finished or expired):
        raise ConfirmationError(
            "The confirmation review is still active or its order deadline has not passed."
        )
    start = next(
        (
            index
            for index, row in enumerate(rows)
            if row.get("messageId") == qa_attempt.get("accepted_id")
        ),
        None,
    )
    if start is None:
        raise ConfirmationError(
            "The confirmation review input is missing from its native timeline."
        )
    challenge = _challenge(binding)
    answers = _confirmation_turn_answers(rows, start, qa_attempt["provider"])
    if any(answer is not None and answer != challenge for answer in answers):
        raise ConfirmationError(
            "The reviewer's final response is adverse and cannot be recorded inconclusive. "
            "The failure stays recorded as failed. The operator decides; further work "
            "needs a new ticket planned under the lead's goal."
        )
    if answers[-1] is None and not expired:
        raise ConfirmationError(
            "The last review turn has no answer. Ask the reviewer to finish, or "
            "record it inconclusive after its order deadline."
        )
    if "reply_proof" in qa_state or "checkpoint_proof" in qa_state:
        raise ConfirmationError(
            "A sealed confirmation review cannot be recorded inconclusive."
        )
    # After an error, or without a live completion before the deadline, nothing can seal it.
    if not expired and status != "error" and reply.confirmation_proof_derivable(
        rows,
        binding["cwd"],
        qa_attempt["accepted_id"],
        qa_state["confirmation_review"],
    ):
        raise ConfirmationError(
            "A reproduction proof is available. Collect the reply and record the verified "
            "confirmation. If it cannot be sealed, record it inconclusive after its order deadline."
        )
    result = dict(
        outcome="inconclusive",
        evidence_hash=digest,
        payload_hash=guidance._hash(payload),
        request_hash=guidance._hash(fields),
    )
    return _inconclusive_marker(
        binding["assignment_id"], qa_state, qa_goal, qa_attempt, result
    )


def mark_inconclusive(db, goal, state, marker):
    """Persist the validated review-without-proof marker with its result transaction."""
    sealed = dict(
        state,
        confirmation_inconclusive=marker,
        revision=state["revision"] + 1,
    )
    cursor = db.execute(
        "UPDATE dispatch SET revision=?, body=? WHERE goal=? AND revision=?",
        (
            sealed["revision"],
            json.dumps(sealed, sort_keys=True),
            goal,
            state["revision"],
        ),
    )
    if cursor.rowcount != 1:
        raise guidance.GuidanceError(
            "Confirmation review changed while recording its result."
        )
    state.update(sealed)


def _confirmation_id(binding: dict[str, str], fields: dict[str, str]) -> str:
    return guidance._hash(
        [
            "failure-confirmation-v1",
            binding,
            fields["qa_assignment_id"],
            fields["qa_goal_id"],
            fields["qa_prompt_hash"],
            fields["qa_evidence"],
            fields["qa_executor"],
            fields["qa_verifier"],
        ]
    )


def _derive(
    db: sqlite3.Connection,
    *,
    assignment_id: str,
    evidence: str,
    original_receipt: dict,
    qa_assignment_id: str,
    qa_evidence: str,
    qa_receipt: dict,
) -> tuple[dict[str, str], dict, dict]:
    qa_goal, qa_prompt, qa_recorded = _result(db, qa_assignment_id, outcome="verified")
    if qa_recorded != qa_evidence:
        raise ConfirmationError("The QA receipt does not match the recorded result.")
    qa_state = _state(db, qa_goal)
    if qa_state is None:
        raise ConfirmationError("QA confirmation requires a dispatched QA order.")
    project_id = _text(
        qa_state.get("confirmation_project_id"),
        "QA confirmation order has no bound project.",
    )
    workspace_id = _text(
        qa_state.get("confirmation_workspace_id"),
        "QA confirmation order has no bound workspace.",
    )
    task = _text(
        qa_state.get("confirmation_task"), "QA confirmation order has no bound task."
    )
    cwd = _path_value(
        qa_state.get("confirmation_cwd"),
        "QA confirmation order has no canonical checkout path.",
        directory=True,
    )
    binding, original_state, original_attempt = _original_binding(
        db,
        assignment_id=assignment_id,
        evidence=evidence,
        original_receipt=original_receipt,
        project_id=project_id,
        workspace_id=workspace_id,
        task=task,
        cwd=cwd,
    )
    if qa_state.get("confirmation_findings") != _digest_text(
        _findings(original_receipt)
    ):
        raise ConfirmationError("The original findings were not delivered to QA.")
    qa_executor, qa_verifier = _qa_state(
        db,
        binding,
        qa_goal=qa_goal,
        qa_assignment_id=qa_assignment_id,
        qa_prompt=qa_prompt,
        qa_evidence=qa_evidence,
        qa_receipt=qa_receipt,
    )
    fields = dict(
        binding,
        qa_assignment_id=qa_assignment_id,
        qa_goal_id=qa_goal,
        qa_prompt_hash=qa_prompt,
        qa_evidence=qa_evidence,
        qa_executor=qa_executor,
        qa_verifier=qa_verifier,
    )
    _digest(fields["qa_prompt_hash"], "The QA prompt digest is invalid.")
    fields["confirmation_id"] = _confirmation_id(binding, fields)
    return fields, original_state, original_attempt


def propose(config_dir: Path, request: dict) -> dict:
    """Return the exact QA challenge bound to one existing lead-recorded failure."""
    if set(request) != _PROPOSE or request.get("kind") != PROPOSE_KIND:
        raise guidance.GuidanceError(
            "Unexpected or missing confirmation proposal fields."
        )
    fields = {key: guidance._text(value) for key, value in request.items()}
    identity = guidance._sha(fields["assignment_id"])
    evidence = guidance._sha(fields["evidence"])
    try:
        _path_value(
            fields["evidence_path"],
            "Expected an absolute original failure receipt path.",
        )
    except ConfirmationError:
        raise guidance.GuidanceError(
            "Expected an absolute original failure receipt path."
        ) from None
    original_receipt, original_digest = guidance._json(
        Path(fields["evidence_path"]), guidance._MAX_EVIDENCE_BYTES
    )
    if original_digest != evidence:
        raise guidance.GuidanceError(
            "The original failure receipt does not match its digest."
        )
    project, _ = guidance._config(config_dir)
    with guidance._history(project) as db:
        binding, state, attempt = _original_binding(
            db,
            assignment_id=identity,
            evidence=evidence,
            original_receipt=original_receipt,
            project_id=fields["project_id"],
            workspace_id=fields["workspace_id"],
            task=fields["task"],
            cwd=fields["cwd"],
        )
        _check_deadline(state, attempt)
        check_reviews(db, identity)
        earlier = _earlier_review(db, identity)
    _check_checkout(binding, project=project)
    marker = _challenge(binding)
    return dict(
        qa_brief=_brief(binding, original_receipt, earlier),
        recorded=False,
        assignment_id=identity,
        evidence=evidence,
        review_response=marker,
        confirmation_review=_digest_text(marker),
        failure_confirmation=binding,
    )


def record(config_dir: Path, request: dict) -> dict:
    """Append one independent confirmation. Exact replay is a no-op."""
    if set(request) != _REQUEST or request.get("kind") != KIND:
        raise guidance.GuidanceError("Unexpected or missing confirmation fields.")
    fields = {key: guidance._text(value) for key, value in request.items()}
    identity = guidance._sha(fields["assignment_id"])
    evidence = guidance._sha(fields["evidence"])
    qa_assignment_id = guidance._sha(fields["qa_assignment_id"])
    qa_evidence = guidance._sha(fields["qa_evidence"])
    for key, message in (
        ("evidence_path", "Expected an absolute original failure receipt path."),
        ("qa_evidence_path", "Expected an absolute QA result receipt path."),
    ):
        try:
            _path_value(fields[key], message)
        except ConfirmationError:
            raise guidance.GuidanceError(message) from None
    original_receipt, original_digest = guidance._json(
        Path(fields["evidence_path"]), guidance._MAX_EVIDENCE_BYTES
    )
    if original_digest != evidence:
        raise guidance.GuidanceError(
            "The original failure receipt does not match its digest."
        )
    qa_receipt, qa_digest = guidance._json(
        Path(fields["qa_evidence_path"]), guidance._MAX_EVIDENCE_BYTES
    )
    if qa_digest != qa_evidence:
        raise guidance.GuidanceError("The QA result receipt does not match its digest.")
    request_hash = guidance._hash(fields)
    project, _ = guidance._config(config_dir)
    with guidance._history(project) as db:
        db.execute(
            """CREATE TABLE IF NOT EXISTS failure_confirmations (
                sequence INTEGER PRIMARY KEY,
                assignment_id TEXT UNIQUE NOT NULL,
                goal_id TEXT NOT NULL,
                evidence TEXT NOT NULL,
                executor TEXT NOT NULL,
                verifier TEXT NOT NULL,
                owner TEXT NOT NULL,
                project_id TEXT NOT NULL,
                workspace_id TEXT NOT NULL,
                task TEXT NOT NULL,
                cwd TEXT NOT NULL,
                prompt_hash TEXT NOT NULL,
                rejected_commit TEXT NOT NULL,
                original_commit TEXT NOT NULL,
                qa_assignment_id TEXT UNIQUE NOT NULL,
                qa_goal_id TEXT NOT NULL,
                qa_prompt_hash TEXT NOT NULL,
                qa_evidence TEXT NOT NULL,
                qa_evidence_path TEXT NOT NULL,
                qa_executor TEXT NOT NULL,
                qa_verifier TEXT NOT NULL,
                request_hash TEXT NOT NULL,
                confirmation_id TEXT UNIQUE NOT NULL)"""
        )
        derived, original_state, original_attempt = _derive(
            db,
            assignment_id=identity,
            evidence=evidence,
            original_receipt=original_receipt,
            qa_assignment_id=qa_assignment_id,
            qa_evidence=qa_evidence,
            qa_receipt=qa_receipt,
        )
        derived["qa_evidence_path"] = fields["qa_evidence_path"]
        derived["request_hash"] = request_hash
        row = db.execute(
            "SELECT request_hash,confirmation_id FROM failure_confirmations WHERE assignment_id=?",
            (identity,),
        ).fetchone()
        answer = dict(
            recorded=False,
            confirmation_id=derived["confirmation_id"],
            assignment_id=identity,
            qa_assignment_id=qa_assignment_id,
            evidence=evidence,
            qa_evidence=qa_evidence,
        )
        if row is not None:
            if row[0] != request_hash:
                raise guidance.GuidanceError(
                    "The assignment already has a different confirmation."
                )
            if row[1] != derived["confirmation_id"]:
                raise guidance.GuidanceError("Stored confirmation evidence changed.")
            return answer
        _check_deadline(original_state, original_attempt)
        try:
            db.execute(
                f"INSERT INTO failure_confirmations ({','.join(_COLUMNS)}) "
                f"VALUES ({','.join('?' for _ in _COLUMNS)})",
                [derived[column] for column in _COLUMNS],
            )
        except sqlite3.IntegrityError:
            row = db.execute(
                "SELECT request_hash,confirmation_id FROM failure_confirmations "
                "WHERE assignment_id=?",
                (identity,),
            ).fetchone()
            if (
                row is not None
                and row[0] == request_hash
                and row[1] == derived["confirmation_id"]
            ):
                return answer
            raise guidance.GuidanceError("Conflicting confirmation evidence.") from None
        answer["recorded"] = True
        return answer


def _row_binding(row: dict) -> dict[str, str]:
    return {key: row[key] for key in BINDING_KEYS}


def verify_expected(db: sqlite3.Connection, expected: dict[str, str]) -> dict:
    """Verify one appended confirmation against exact expected failure facts."""
    if "failure_confirmations" not in _tables(db):
        raise MissingConfirmation("independent_confirmation_required")
    wanted = _binding(expected)
    row = db.execute(
        "SELECT * FROM failure_confirmations WHERE assignment_id=?",
        (wanted["assignment_id"],),
    ).fetchone()
    if row is None:
        raise MissingConfirmation("independent_confirmation_required")
    names = [
        item[0]
        for item in db.execute(
            "SELECT * FROM failure_confirmations LIMIT 0"
        ).description
    ]
    stored = dict(zip(names, row))
    binding = _binding(_row_binding(stored))
    if binding != wanted:
        raise ConfirmationError("confirmation_mismatch")
    original = _result(db, binding["assignment_id"], outcome="failed")
    if original != (binding["goal_id"], binding["prompt_hash"], binding["evidence"]):
        raise ConfirmationError("confirmation_unproven")
    original_state, original_attempt = _verify_original_state(db, binding)
    _check_deadline(original_state, original_attempt)
    qa_path = _path_value(
        stored.get("qa_evidence_path"), "QA result receipt path", directory=False
    )
    try:
        qa_receipt, qa_digest = guidance._json(
            Path(qa_path), guidance._MAX_EVIDENCE_BYTES
        )
    except guidance.GuidanceError:
        raise ConfirmationError("confirmation_unproven") from None
    if qa_digest != stored.get("qa_evidence"):
        raise ConfirmationError("confirmation_unproven")
    qa_result = _result(db, stored.get("qa_assignment_id"), outcome="verified")
    if qa_result != (
        stored.get("qa_goal_id"),
        stored.get("qa_prompt_hash"),
        stored.get("qa_evidence"),
    ):
        raise ConfirmationError("confirmation_unproven")
    fields = dict(
        binding,
        qa_assignment_id=stored["qa_assignment_id"],
        qa_goal_id=stored["qa_goal_id"],
        qa_prompt_hash=stored["qa_prompt_hash"],
        qa_evidence=stored["qa_evidence"],
        qa_executor=stored["qa_executor"],
        qa_verifier=stored["qa_verifier"],
    )
    if _confirmation_id(binding, fields) != stored.get("confirmation_id"):
        raise ConfirmationError("confirmation_unproven")
    qa_executor, qa_verifier = _qa_state(
        db,
        binding,
        qa_goal=stored["qa_goal_id"],
        qa_assignment_id=stored["qa_assignment_id"],
        qa_prompt=stored["qa_prompt_hash"],
        qa_evidence=stored["qa_evidence"],
        qa_receipt=qa_receipt,
    )
    if (
        stored.get("qa_executor") != qa_executor
        or stored.get("qa_verifier") != qa_verifier
    ):
        raise ConfirmationError("confirmation_unproven")
    return dict(
        binding,
        confirmation_id=stored["confirmation_id"],
        qa_assignment_id=stored["qa_assignment_id"],
        qa_evidence=stored["qa_evidence"],
    )

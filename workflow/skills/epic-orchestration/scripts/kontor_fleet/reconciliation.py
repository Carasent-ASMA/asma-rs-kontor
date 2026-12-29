"""Read-only evidence checks. No order, lease, approval or result is issued here."""

from __future__ import annotations

import hashlib
import json
import re
from datetime import datetime, timezone
from pathlib import Path

from . import direct, guidance, verified_qa


def _git(path, *args):
    # No fetch from partial clones, ref update, status refresh or checkout filters.
    return verified_qa._swe_git(path, "--no-lazy-fetch", *args)


def _checkpoint(order):
    return dict(assignment_id=order["failed_assignment_id"], evidence=order["evidence"],
                baseline=order["original_commit"], revision=order["rejected_commit"])


def _fresh_matches(place, order, history, fresh):
    return (len(history) == 1 and fresh == _checkpoint(order)
            and history[0]["assignment_id"] == fresh["assignment_id"]
            and history[0].get("goal_id", order["failed_goal_id"]) == order["failed_goal_id"]
            and history[0]["evidence"] == fresh["evidence"]
            and history[0]["rejected_commit"] == fresh["revision"] == place["commit"]
            and fresh["baseline"] != fresh["revision"])


def native_limits(place, validated, prompts):
    """Check immutable orders after full native history and receipt verification.

    Only an independently bound delivery checkpoint may fill a missing limit.
    It cannot reset a rejection chain or override any recorded deadline.
    """
    from .dispatch import DispatchError, _utc_deadline, require

    history = validated["history"]
    previous = validated["original_commit"]
    ceiling = _utc_deadline(validated["original_expires_at"], "Invalid original deadline.")
    fresh = validated.get("fresh_checkpoint")
    if fresh is not None:
        require(_fresh_matches(place, validated, history, fresh) and ceiling > datetime.now(timezone.utc),
                "Require an independently authorized checkpoint for the exact failed order.")
    deadline = None
    for entry, prompt in zip(history, prompts, strict=True):
        lines = prompt.splitlines()
        baselines = [line[10:] for line in lines if line.startswith("Baseline: ")]
        limits = [line[9:] for line in lines if line.startswith("Expires: ")]
        if fresh is not None:
            # An ambiguous or malformed old field must never count as absent.
            declared = [s for s in lines if re.match(r"\s*(baseline|expires)\s*:", s, re.I)]
            require(len(declared) == len(baselines) + len(limits),
                    "Malformed historical assignment limits.")
            if not baselines:
                baselines = [fresh["baseline"]]
            if not limits:
                limits = [validated["original_expires_at"]]
        require(len(baselines) == len(limits) == 1,
                "Missing or changed original assignment limits.")
        require(baselines[0] in (previous, validated["original_commit"]),
                "Earlier assignment baseline changed without a proven predecessor.")
        current = entry["rejected_commit"]
        if previous != current:
            try:
                _git(place["cwd"], "merge-base", "--is-ancestor", previous, current)
            except ValueError:
                raise DispatchError("Cannot prove rejected revision baseline continuity.") from None
        previous = current
        expiry = _utc_deadline(limits[0], "Missing earlier deadline.")
        deadline = expiry if deadline is None else min(deadline, expiry)
    require(deadline == ceiling or (fresh is not None and deadline > ceiling),
            "Missing or changed original assignment limits. Correction extends an earlier deadline.")


def inspect(db, place, *, fresh_checkpoint=None):
    """Report a blocker for a named predecessor, never infer one from a title.

    The caller supplies its read snapshot and any separately verified grant.
    A clear result is still subject to native timeline and full admission checks.
    """
    from .dispatch import _CORRECTION_UUID, _correction, _effective_result, _history_entry, _utc_deadline

    intent = _correction(place)
    if intent is None:
        return None
    identity = guidance._sha(intent["failed_assignment_id"])
    decision = guidance._hash(["historical-rejection-v1", identity])

    def gap(reason, condition, action, *, terminal=False):
        return dict(status="terminal" if terminal else "held", reason=reason,
                    owner="delivery_lead", action=action, condition=condition,
                    decision_id=decision, replay=False)

    tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    row = db.execute("""SELECT scope,goal_id,prompt_hash,outcome,evidence_hash
        FROM pins LEFT JOIN results USING(assignment_id) WHERE assignment_id=?""",
        (identity,)).fetchone() if {"pins", "results"} <= tables else None
    if row is None:
        return gap("unknown_predecessor", "pinned_assignment", "locate_original_project_ledger")
    scope, goal, prompt, outcome, evidence = row
    if "reassessments" in tables:
        adverse = db.execute("""SELECT original_evidence_hash,evidence_hash FROM reassessments
                                WHERE assignment_id=?""", (identity,)).fetchone()
        if adverse:
            outcome, evidence = _effective_result(outcome, evidence, *adverse)
    if (identity != guidance._hash([scope, goal]) or goal != intent["failed_goal_id"]
            or outcome != "failed" or evidence != intent.get("evidence")
            or intent.get("prompt_hash", prompt) != prompt):
        return gap("rejection_mismatch", "effective_failed_result", "reconcile_original_verdict")
    try:
        path = Path(intent["evidence_path"])
        if not path.is_absolute():
            raise ValueError
        receipt, digest = guidance._json(path, guidance._MAX_EVIDENCE_BYTES)
        if digest != evidence:
            raise ValueError
    except (KeyError, OSError, TypeError, ValueError):
        return gap("rejection_receipt_required", "pinned_receipt_digest", "locate_original_receipt")
    try:
        review = direct._mapping(receipt["evidence"])
        if (receipt.get("assignment_id") != identity
                or receipt.get("outcome") != "failed" or receipt.get("executor") != intent["agent_id"]
                or not _CORRECTION_UUID.fullmatch(receipt.get("verifier", ""))
                or receipt["verifier"] in (receipt["executor"], intent.get("prior_owner"))
                or review.get("module_placement") != intent.get("module_placement")
                or review.get("revision") != place["commit"] or place["commit"] != intent["rejected_commit"]):
            raise ValueError
    except (KeyError, TypeError, ValueError):
        return gap("rejection_revision_unproven", "independent_rejected_revision",
                   "obtain_separate_independent_checkpoint_review", terminal=True)

    prior = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone() if "dispatch" in tables else None
    if not prior:
        if fresh_checkpoint is not None:
            history = [_history_entry(row, i) for i, row in enumerate(intent["rejection_history"], 1)]
            if (type(intent["round"]) is int and intent["round"] == 1
                    and _fresh_matches(place, intent, history, fresh_checkpoint)
                    and _utc_deadline(intent["original_expires_at"], "Invalid ceiling.") > datetime.now(timezone.utc)):
                return None
            return gap("checkpoint_mismatch", "authorized_failed_order", "reconcile_original_checkpoint")
        return gap("native_order_required", "pinned_baseline_and_expiry_or_authorized_checkpoint",
                   "verify_original_order_or_use_independently_authorized_new_goal")
    state = direct._mapping(json.loads(prior[0], object_pairs_hook=direct._unique))
    if direct._mapping(state.get("delivery", {})).get("id") != place.get("delivery_id"):
        return gap("mandate_mismatch", "same_original_authority", "restore_original_mandate")
    attempts = state.get("attempts")
    attempt = direct._mapping(attempts[-1]) if isinstance(attempts, list) and attempts else {}
    if (state.get("phase") != "accepted" or attempt.get("assignment_id") != identity
            or attempt.get("agent_id") != intent["agent_id"]
            or attempt.get("prompt_hash") != prompt
            or state.get("slot") != guidance._hash([place["project_id"], place["workspace_id"]])):
        return gap("unconfirmed_predecessor", "same_slot_accepted_order", "reconcile_original_send")
    proof = direct._mapping(state.get("correction_proof") or {})
    baseline = proof.get("original_commit", attempt.get("placement_commit"))
    expiry = proof.get("original_expires_at", attempt.get("placement_expiry"))
    if not baseline or not expiry:
        return gap("missing_original_limits", "accepted_order_with_limits", "verify_pinned_native_order")
    if expiry != intent.get("original_expires_at") or baseline != intent.get("original_commit"):
        return gap("original_limits_changed", "unchanged_original_limits", "use_immutable_placement")
    if _utc_deadline(expiry, "Invalid original deadline.") <= datetime.now(timezone.utc):
        return gap("hard_deadline_expired", "explicit_new_authority", "retain_stop_and_resolve_goal", terminal=True)
    return None


_PIN = "config-example/orchestration/workflow-pack.yml"
_MIRRORS = (".agents/skills/", ".github/skills/")
_PACKAGE = "epic-orchestration/scripts/kontor_fleet/"


def _pin(catalog):
    head = _git(catalog, "rev-parse", "HEAD").decode().strip()
    doc = direct._mapping(direct.load_settings(_git(catalog, "cat-file", "blob", f"{head}:{_PIN}")))
    revision = guidance._text(doc["revision"])
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError
    return head, guidance._text(doc["repository"]), revision


def _verify_catalog(root, head):
    """Match the committed Fleet and pack resources, index and working bytes."""
    from . import dispatch

    paths = [_PIN, *(base + part for base in _MIRRORS for part in ("epic-orchestration", ".pack"))]
    if (_git(root, "diff-index", "--cached", "--no-ext-diff", "--no-textconv", head, "--", *paths)
            or _git(root, "ls-files", "--others", "-z", "--", *paths)):
        raise ValueError
    entries = _git(root, "ls-files", "-v", "-z", "--", *paths)
    ignored = _git(root, "ls-files", "--others", "--ignored", "--exclude-standard", "-z",
                   "--", *verified_qa._SWE_IGNORED_SPECS)
    if (any(row[:2] != b"H " for row in entries.split(b"\0") if row)
            or any(verified_qa._ignored_override(raw.decode()) for raw in ignored.split(b"\0") if raw)):
        raise ValueError
    files, blobs = {}, {}
    for row in _git(root, "ls-tree", "-rz", head, "--", *paths).split(b"\0"):
        if not row:
            continue
        info, key = row.decode().split("\t", 1)
        name = root / key
        if not info.startswith("100644 blob ") or name.resolve(strict=True) != name or not name.is_file():
            raise ValueError
        oid = info.split()[-1]
        if oid not in blobs:
            blobs[oid] = _git(root, "cat-file", "blob", oid)
        if name.read_bytes() != blobs[oid]:
            raise ValueError
        files[key] = blobs[oid]
    left, right = [{k[len(base):]: value for k, value in files.items() if k.startswith(base)}
                   for base in _MIRRORS]
    installed = {f.name: f.read_bytes() for f in Path(dispatch.__file__).resolve().parent.glob("*.py")}
    if (left != right or not any(key.startswith(".pack/") for key in left)
            or {k[len(_PACKAGE):]: v for k, v in left.items() if k.startswith(_PACKAGE)} != installed):
        raise ValueError
    return hashlib.sha256(installed["dispatch.py"]).hexdigest()


def workflow(task_catalog: Path, installed_catalog: Path, installed_revision: str):
    """Select a verified read-only overlay. Neither catalog is checked out or reset."""
    try:
        for root in (task_catalog, installed_catalog):
            if (not root.is_absolute() or root.resolve(strict=True) != root
                    or _git(root, "rev-parse", "--show-toplevel").decode().strip() != str(root)):
                raise ValueError
        task, repo, old = _pin(task_catalog)
        selected, source, pin = _pin(installed_catalog)
        if repo != source or pin != installed_revision:
            raise ValueError
        common = _git(installed_catalog, "merge-base", task, selected).decode().strip()
        if common == selected and old != pin:
            raise ValueError
        sha = _verify_catalog(installed_catalog, selected)
        if _pin(task_catalog)[0] != task or _pin(installed_catalog)[0] != selected:
            raise ValueError
    except (OSError, ValueError, KeyError, RuntimeError, direct.yaml.YAMLError):
        return dict(status="held", owner="delivery_lead", reason="workflow_mismatch",
                    action="pair_clean_installed_catalog", condition="matching_installed_fleet_and_pinned_mirrors")
    return dict(status="ready", action="use_installed_catalog", diverged=old != pin,
                task_commit=task, task_revision=old, common_base=common,
                installed_commit=selected, installed_revision=pin, dispatcher_sha256=sha)

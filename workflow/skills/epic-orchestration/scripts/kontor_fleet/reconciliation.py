"""Read-only evidence checks. No order, lease, approval or result is issued here."""

from __future__ import annotations

import hashlib
import json
import re
from datetime import datetime, timezone
from pathlib import Path

from . import confirmation, direct, guidance, verified_qa


def _git(path, *args):
    # No fetch from partial clones, ref update, status refresh or checkout filters.
    return verified_qa._swe_git(path, "--no-lazy-fetch", *args)


def _checkpoint(order):
    return dict(assignment_id=order["failed_assignment_id"], evidence=order["evidence"],
                baseline=order["original_commit"], revision=order["rejected_commit"])


def _fresh_matches(place, order, history, fresh):
    expected = _checkpoint(order)
    if "checkpoint_path" in order.get("intent", order):
        # The separate review and digest are authenticated by inspect().
        if "context" in fresh:
            expected["context"] = fresh["context"]
        expected.update(current=place["commit"], reviewer=fresh["reviewer"],
                        review_sha256=fresh["review_sha256"])
    return (len(history) == 1 and fresh == expected
            and history[0]["assignment_id"] == fresh["assignment_id"]
            and history[0].get("goal_id", order["failed_goal_id"]) == order["failed_goal_id"]
            and history[0]["evidence"] == fresh["evidence"]
            and history[0]["rejected_commit"] == fresh["revision"]
            and fresh.get("current", fresh["revision"]) == place["commit"]
            and fresh["baseline"] != fresh["revision"])


def _declarations(prompt, fresh):
    from .dispatch import require

    lines = prompt.splitlines()
    baselines = [line[10:] for line in lines if line.startswith("Baseline: ")]
    limits = [line[9:] for line in lines if line.startswith("Expires: ")]
    if fresh is not None:
        # Ambiguous or malformed declarations never count as absent.
        declared = [s for s in lines if re.match(r"\s*(baseline|expires)\s*:", s, re.I)]
        require(len(declared) == len(baselines) + len(limits) and len(limits) <= 1
                and (not baselines or baselines == [fresh["baseline"]]),
                "Malformed historical assignment limits.")
        baselines = [fresh["baseline"]]
    return baselines, limits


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
        baselines, limits = _declarations(prompt, fresh)
        if fresh is not None and not limits:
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


def reviewed_inputs(rows, owner, checkpoint, *, native=True):
    """Recognize only the exact peer prefix separately classified by the reviewer and issuer."""
    from .dispatch import _sha, _structured_parent_text, _uuid4, require

    if not checkpoint or "context" not in checkpoint:
        return {}
    context = checkpoint["context"]
    error = "Historical parent context changed."
    require(isinstance(context, list) and context, error)
    kinds = [entry["kind"] for entry in context]
    first = int(kinds[0] == "readiness")
    require(kinds[first:first + 1] == ["order"]
            and all(kind == "clarification" for kind in kinds[first + 1:]), error)
    peers = {}
    title = None
    for pos, row in enumerate(rows):
        if len(peers) == len(context):
            break
        peer = _structured_parent_text(row)
        if peer is None:
            if len(peers) <= first:
                require(native and pos == 1 and first and row.get("type") == "assistant_message"
                        and row.get("text", "").strip() == "READY", error)
            continue
        sender, text, message = peer
        kind = kinds[len(peers)]
        header = text.splitlines()[0]
        if kind != "order":
            require(not any(re.match(r"\s*(baseline|expires)\s*:", line, re.I)
                            for line in text.splitlines()), error)
        title = title or header
        require(sender == owner and message not in peers and title == header
                and (not native or kind != "order" or pos == 2 * first)
                and context[len(peers)] == dict(kind=kind, message_id=_uuid4(message, error),
                                                sha256=_sha(text)), error)
        peers[message] = kind
    require(len(peers) == len(context), error)
    return peers


def _context(db, path, intent, review, prompt):
    raw = guidance._read_bytes(path.with_name("messages.json"), guidance._MAX_EVIDENCE_BYTES, private=True)
    messages = json.loads(raw.decode(), object_pairs_hook=direct._unique)
    context = review["context"]
    if not isinstance(messages, list) or len(messages) != len(context):
        raise ValueError
    reviewed_inputs(messages, intent["prior_owner"], review, native=False)
    for entry in context:
        if entry["kind"] == "order":
            if entry["sha256"] != prompt:
                raise ValueError
        elif db.execute("SELECT 1 FROM pins WHERE prompt_hash=?", (entry["sha256"],)).fetchone():
            raise ValueError
    return context


def _supplement(db, place, intent, receipt, prompt):
    """Reconstruct facts, never authority. Only the independent issuer can pin these bytes."""
    from .dispatch import _CORRECTION_COMMIT, _CORRECTION_UUID

    path = Path(intent["checkpoint_path"])
    if not path.is_absolute() or path.resolve(strict=True) != path:
        raise ValueError
    review, digest = guidance._json(path, private=True)
    report = guidance._read_bytes(path.with_name("report.md"), guidance._MAX_EVIDENCE_BYTES, private=True)
    order = guidance._read_bytes(path.with_name("order.txt"), guidance._MAX_EVIDENCE_BYTES, private=True)
    reviewer = review["reviewer"]
    if (not report.decode().strip() or hashlib.sha256(order).hexdigest() != prompt
            or intent["prompt_hash"] != prompt or not _CORRECTION_UUID.fullmatch(intent["agent_id"])
            or not re.fullmatch(r"codex:/root(?:/[A-Za-z0-9_-]+)+", reviewer)
            or reviewer.split("/")[-1] in {intent["agent_id"], receipt["verifier"], intent["prior_owner"],
                                          intent.get("recovery_authorization", {}).get("worker")}):
        raise ValueError
    anchor = dict(_checkpoint(intent), current=place["commit"], reviewer=reviewer, review_sha256=digest)
    sequence, = db.execute("SELECT sequence FROM results WHERE assignment_id=?",
                           (anchor["assignment_id"],)).fetchone()
    facts = dict(schema="kontor/checkpoint-review@1", outcome="failure_confirmed",
                 sequence=sequence, prompt_hash=prompt, goal_id=intent["failed_goal_id"],
                 executor=intent["agent_id"], verifier=receipt["verifier"],
                 report_sha256=hashlib.sha256(report).hexdigest(),
                 **{key: place[key] for key in ("project_id", "workspace_id", "epic", "task", "cwd")})
    root = Path(place["cwd"])
    if not root.is_absolute() or root.resolve(strict=True) != root:
        raise ValueError
    origin, = _git(root, "config", "--local", "--get-all", "remote.origin.url").decode().splitlines()
    branch = _git(root, "symbolic-ref", "HEAD").decode().strip()
    facts.update(repository=guidance._text(origin), branch=branch, **_checkpoint(intent),
                 current=place["commit"], reviewer=reviewer)
    if "context" in review:
        facts["context"] = anchor["context"] = _context(db, path, intent, review, prompt)
    if (review != facts or type(review["sequence"]) is not int or not branch.startswith("refs/heads/")
            or _git(root, "rev-parse", "--show-toplevel").decode().strip() != str(root)):
        raise ValueError
    for key in ("baseline", "revision", "current"):
        rev = facts[key]
        if (not _CORRECTION_COMMIT.fullmatch(rev)
                or _git(root, "cat-file", "-t", rev) != b"commit\n"):
            raise ValueError
    # Never label artifacts by their position. Require agreement with every
    # structured fact, and corroborate both commits in an unlabelled receipt.
    evidence = receipt["evidence"]
    for key in ("revision", "baseline"):
        if key in evidence:
            if evidence[key] != facts[key]:
                raise ValueError
        elif not isinstance(evidence.get("artifacts"), list) or facts[key] not in evidence["artifacts"]:
            raise ValueError
    _git(root, "merge-base", "--is-ancestor", facts["baseline"], facts["revision"])
    _git(root, "merge-base", "--is-ancestor", facts["revision"], facts["current"])
    return anchor, order.decode()


def _historical(db, place, intent, receipt, prompt, fresh, gap):
    from .dispatch import _history_entry, _utc_deadline

    try:
        anchor, order = _supplement(db, place, intent, receipt, prompt)
        history = [_history_entry(row, i) for i, row in enumerate(intent["rejection_history"], 1)]
        if (type(intent["round"]) is not int or intent["round"] != 1
                or not _fresh_matches(place, intent, history, anchor)):
            raise ValueError
    except (KeyError, TypeError, ValueError, OSError, AttributeError, RecursionError):
        return gap("checkpoint_unproven", "matching_private_review_order_and_ancestry",
                   "verify_checkpoint_files_receipt_identity_and_git_history")
    try:
        _, limits = _declarations(order, anchor)
        if limits and _utc_deadline(limits[0], "Invalid original deadline.") <= datetime.now(timezone.utc):
            return gap("hard_deadline_expired", "explicit_new_authority", "retain_stop_and_resolve_goal", terminal=True)
    except ValueError:
        return gap("checkpoint_limits_changed", "original_limits_preserved", "verify_pinned_native_limits")
    if fresh is None:
        return dict(gap("bounded_continuation_required", "verified_goal_or_legacy_mandate",
                        "locate_approved_goal_and_verify_review_and_resource_coverage"), checkpoint=anchor)
    if fresh != anchor:
        return gap("checkpoint_mismatch", "authorized_review_digest", "restore_the_authorized_checkpoint")
    try:
        if _utc_deadline(intent["original_expires_at"], "Invalid ceiling.") <= datetime.now(timezone.utc):
            return gap("hard_deadline_expired", "explicit_new_authority", "retain_stop_and_resolve_goal", terminal=True)
        native_limits(place, dict(intent, history=history, fresh_checkpoint=anchor), [order])
    except (KeyError, TypeError, ValueError):
        return gap("checkpoint_limits_changed", "original_limits_preserved", "verify_pinned_native_limits")
    return None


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
                or receipt["verifier"] == receipt["executor"]
                or review.get("module_placement") != intent.get("module_placement")
                or ("checkpoint_path" not in intent and
                    (review.get("revision") != place["commit"] or place["commit"] != intent["rejected_commit"]))):
            raise ValueError
    except (KeyError, TypeError, ValueError):
        return gap("rejection_revision_unproven", "independent_rejected_revision",
                   "attach_verified_checkpoint_review_and_bounded_mandate", terminal=True)
    prior = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone() if "dispatch" in tables else None
    recorded = {}
    if prior is not None:
        try:
            parsed = json.loads(prior[0], object_pairs_hook=direct._unique)
            if isinstance(parsed, dict):
                recorded = parsed
        except (TypeError, ValueError, direct.DirectRouteError):
            recorded = {}
    owners = confirmation.owner_identities(db, goal, recorded)
    if len(owners) > 1:
        return gap("unconfirmed_predecessor", "same_original_owner", "reconcile_original_owner")
    owner = next(iter(owners), None)
    if owner is None:
        owner = intent.get("prior_owner")
    lead_recorded = receipt["verifier"] == owner

    def confirmed():
        if not lead_recorded:
            return None
        expected = dict(
            assignment_id=identity,
            goal_id=goal,
            evidence=evidence,
            executor=receipt["executor"],
            verifier=receipt["verifier"],
            owner=owner,
            project_id=place["project_id"],
            workspace_id=place["workspace_id"],
            task=place["task"],
            cwd=place["cwd"],
            prompt_hash=prompt,
            rejected_commit=intent["rejected_commit"],
            original_commit=intent["original_commit"],
        )
        try:
            confirmation.verify_expected(db, expected)
        except confirmation.ExpiredConfirmation as error:
            result = gap(
                "hard_deadline_expired",
                "explicit_new_authority",
                "retain_stop_and_resolve_goal",
                terminal=True,
            )
            result["message"] = str(error)
            return result
        except confirmation.MissingConfirmation:
            attempts = recorded.get("attempts") or [{}]
            if (not attempts[-1].get("placement_commit")
                    or not attempts[-1].get("work_key")):
                return gap("historical_order_unproven", "original_baseline_and_work_key",
                           "retain_incomplete_original_order", terminal=True)
            try:
                confirmation.check_reviews(db, identity)
            except confirmation.ConfirmationError:
                return gap("review_reconciliation_required", "independent_reconciliation",
                           "reconcile_previous_failure_review", terminal=True)
            return gap("rejection_revision_unproven", "independent_rejected_revision",
                       "confirm_original_failure_with_independent_qa_review", terminal=True)
        except (KeyError, TypeError, ValueError):
            return gap("confirmation_unproven", "verified_confirmation_for_original_failure",
                       "verify_fresh_sealed_qa_confirmation_reply", terminal=True)
        return None

    denied = confirmed()
    if denied:
        return denied
    if (owners or lead_recorded) and intent.get("prior_owner") != owner:
        return gap("rejection_mismatch", "original_owner_preserved",
                   "preserve_original_owner_and_receipt", terminal=True)
    if "checkpoint_path" in intent:
        if prior:
            return gap("existing_dispatch", "original_dispatch_limits", "use_original_dispatch_history")
        return _historical(db, place, intent, receipt, prompt, fresh_checkpoint, gap)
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
        from . import delivery

        record = delivery._read(place["delivery_id"], envelope=True) if place.get("delivery_id") else {}
        pin = record.get("lifecycle", {}).get("prior_writers", {}).get(place["task"])
        if ("delivery" in state or not pin or pin["assignment"] != identity
                or pin["revision"] != intent["rejected_commit"] or pin["state"] != guidance._hash(state)
                or record["terms"]["owner"] != owner or intent["prior_owner"] != owner):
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


def _recovery_root():
    """An administrator publishes readbacks outside project, operator and worker homes."""
    import os
    import sys

    if os.geteuid() == 0:
        raise ValueError("Administrative recovery requires a separate worker account.")
    root = Path("/private/var/db" if sys.platform == "darwin" else "/var/lib") / "kontor/recovery"
    for path in (*reversed(root.parents), root):
        info = path.lstat()
        if (path.is_symlink() or not path.is_dir() or info.st_uid or info.st_mode & 0o022
                or os.access(path, os.W_OK)):
            raise ValueError("Expected a protected system recovery directory.")
    return root, 0


def recovery_readback(project, assignment):
    """Read a single published generation. Never accept a supplied path or a user-owned assertion."""
    import os
    import stat

    root, owner = _recovery_root()
    folder = root / guidance._hash([project, assignment])

    def version(info):
        return info.st_dev, info.st_ino, info.st_size, info.st_ctime_ns, info.st_mtime_ns

    before = {}
    docs = []
    for path in (folder, folder / "grant.json", folder / "sources.json", folder / "targets.json"):
        info = path.lstat()
        if (info.st_uid != owner or info.st_mode & 0o022 or owner != os.geteuid() and os.access(path, os.W_OK)
                or (not stat.S_ISDIR(info.st_mode) if path == folder else
                    not stat.S_ISREG(info.st_mode) or info.st_nlink != 1)):
            raise ValueError("Untrusted administrative readback.")
        if path != folder:
            docs.append(guidance._json(path)[0])
        before[path] = version(info)
    if any(version(path.lstat()) != expected for path, expected in before.items()):
        raise ValueError("Changed administrative readback.")
    return docs

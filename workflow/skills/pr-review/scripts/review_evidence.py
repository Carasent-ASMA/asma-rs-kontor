"""Review evidence shared by direct workflow consumers.

The host supplies an owned Git checkout, trusted desk records and any
already authorized replacement. The host owns authorization, effects,
locking and persistence. Only record_findings updates its input records.
No forge, runtime session, project configuration or network is required.
"""
from __future__ import annotations

import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess


def _commit(value):
    return isinstance(value, str) and value != "0" * 40 and re.fullmatch("[0-9a-f]{40}", value)


def _git(root, *args):
    """Read only local objects. Interpret repository paths literally."""
    if not root.is_absolute():
        raise ValueError("restore the owned review checkout")
    try:
        return subprocess.run(
            ["git", "-C", str(root), "--no-replace-objects", "--literal-pathspecs", *args],
            capture_output=True, check=True, timeout=10,
            env={**os.environ, "GIT_NO_LAZY_FETCH": "1", "GIT_TERMINAL_PROMPT": "0"},
        ).stdout
    except (OSError, subprocess.SubprocessError) as exc:
        raise ValueError("restore the comparison commits and recheck the same operation") from exc


def finding_key(finding: dict) -> str:
    """A matching hint; file separates unrelated defects with identical wording."""
    problem = " ".join(str(finding.get("problem") or "").lower().split())
    root = str(finding.get("root_cause") or problem)
    if not root.strip():
        raise ValueError("finding needs a concrete problem")
    return hashlib.sha256((str(finding.get("file") or "") + "\0" + root).encode()).hexdigest()


def record_findings(entry: dict, findings: list[dict], head: str, *, confirmed=False) -> list[dict]:
    """Keep all findings and preserve ids across seats, line moves and rounds."""
    ledger = entry.setdefault("findings", [])
    by_id = {f["id"]: f for f in ledger}
    by_key = {f["key"]: f for f in ledger}
    for finding in findings:
        key = finding_key(finding)
        known = by_id.get(finding.get("id"))
        if finding.get("id") and (known is None or known["key"] != key):
            raise ValueError("finding ID is unknown or was rebound to a different problem")
        known = known or by_key.get(key)
        if known is None:
            known = {"id": f"F{len(ledger) + 1}", "key": key,
                     "problem": finding["problem"], "root_cause": finding.get("root_cause"),
                     "label": finding["label"],
                     "file": finding.get("file"), "line": finding.get("line"),
                     "outcome": "open", "sightings": []}
            ledger.append(known)
            by_id[known["id"]] = known
            by_key[key] = known
        sighting = {"head": head, "file": finding.get("file"),
                    "line": finding.get("line"), "seat": finding.get("seat")}
        if sighting not in known["sightings"]:
            known["sightings"].append(sighting)
        finding["id"] = known["id"]
        if confirmed:
            kept = finding.get("decision", "keep") == "keep"
            known.update(confirmed_head=head if kept else None, label=finding["label"],
                         seat=finding.get("seat"), fix_files=finding.get("fix_files", []),
                         outcome="open" if kept else "rejected")
            known.update({name: finding.get(name) for name in ("proof", "failing_case", "fix")})
            if not kept:
                known["reason"] = finding.get("reason") or finding.get("proof")
            if finding.get("outcome") not in {None, "open"}:
                known.update({name: finding.get(name) for name in
                              ("outcome", "reason", "fixed_sha", "duplicate_of")})
            if finding.get("repair_of"):
                known["repair_of"] = finding["repair_of"]
    return findings


def review_progress(entry: dict, head: str, base: str, *, replaced=None) -> dict:
    """Identify new work from immutable Git objects and the desk's unresolved feedback."""
    budget = entry["review_budget"]
    if any((budget.get("exhausted"), entry.get("delta_exhausted"), entry.get("correction_exhausted"))):
        raise ValueError("reconcile the recorded hold before further review")
    if not (_commit(head) and _commit(base)):
        raise ValueError("verify the requested head and base")
    root = Path(entry.get("room_workspace_cwd") or "")

    def diff(start, end, mode, *, topic=False):
        revisions = [start + "..." + end] if topic else [start, end]
        return _git(root, "diff", "--no-ext-diff", "--no-textconv", "--no-renames",
                    "--no-abbrev", "-z", mode, *revisions, "--")

    raw = diff(base, head, "--raw", topic=True)
    if not raw:
        raise ValueError("no reviewable changes against the base")
    # Distinguish relevant base movement from unrelated activity on the default branch.
    paths = set(os.fsdecode(raw).split("\0")[1::2])
    effective = diff(base, head, "--raw").split(b"\0")
    affected = sorted((metadata.hex(), path.hex()) for metadata, path in zip(effective[::2], effective[1::2])
                      if os.fsdecode(path) in paths)
    signature = hashlib.sha256(raw + json.dumps(affected).encode()).hexdigest()
    rounds = budget.get("rounds")
    if not isinstance(rounds, list) or any(
            not isinstance(row, dict) or not isinstance(row.get("progress"), dict)
            or not re.fullmatch("[0-9a-f]{64}", str(row["progress"].get("change", "")))
            or not isinstance(row["progress"].get("feedback"), list)
            or any(not isinstance(key, str) or not key for key in row["progress"]["feedback"])
            for row in rounds):
        raise ValueError("reconcile missing review evidence")
    ids = (entry.get("feedback_awaiting") or {}).get("ids") or []
    if not isinstance(ids, list) or any(not isinstance(key, str) or not key for key in ids):
        raise ValueError("reconcile missing feedback identities")
    feedback = sorted(set(ids))
    seen = {key for row in rounds for key in row["progress"].get("feedback", [])}
    fresh = [key for key in feedback if key not in seen]
    receipt = {"change": signature, "feedback": fresh, "basis": "initial"}
    if not rounds:
        return receipt
    prior = rounds[-1]
    if replaced and replaced.get("round") == prior["id"] and prior["head"] == head:
        return dict(receipt, basis="authorized replacement")
    if fresh:
        return dict(receipt, basis="new feedback")
    if any(row["progress"].get("change") == signature for row in rounds):
        raise ValueError("already assessed this change, wait for changed work or new feedback")
    old_head, old_base = prior.get("head"), prior.get("base")
    if not (_commit(old_head) and _commit(old_base)):
        raise ValueError("restore the previous review identity")
    # Unresolved questions and inherited issues do not prove correction work.
    # Keep old rows without labels conservative and route new evidence normally.
    open_files = {path for item in entry.get("findings", []) if item.get("outcome") == "open"
                  and item.get("label") not in {"question", "pre-existing"}
                  for path in [item.get("file"), *(item.get("fix_files") or [])] if path}
    if old_head != head:
        touched = set(os.fsdecode(diff(old_head, head, "--name-only")).split("\0")) - {""}
        if touched and (not open_files or touched & open_files):
            return dict(receipt, basis="changed work")
    if old_base != base:
        affected = set(os.fsdecode(diff(old_base, base, "--name-only")).split("\0")) - {""}
        if affected & (open_files | paths):
            return dict(receipt, basis="affected base")
    raise ValueError("show a change relevant to the open findings or affected base")


def delta_eligible(entry, head, base, review=None, criteria_revision=None):
    delta = entry.get("delta_review") or {}
    prior = delta.get("previous_results") or {}
    policy = review if review is not None else entry.get("review") or {}
    criteria = criteria_revision if criteria_revision is not None else entry.get("criteria_revision")
    return bool(delta.get("head") == head and delta.get("base") == base
                and prior.get("head") == delta.get("from_head")
                and prior.get("base") == base and prior.get("tier") == policy.get("tier")
                and delta.get("criteria_revision") == criteria
                and (delta.get("previous_review") or {}).get("version") == policy.get("version")
                and set((delta.get("previous_review") or {}).get("seats", [])) == set(policy.get("seats", [])))


def verify_repair_progress(entry, fixes, pr, findings, head):
    """Only a fresh independent failure and a new remedy can repeat a direct repair."""
    def normalized(value):
        return " ".join(value.lower().split()) if isinstance(value, str) else ""

    checkout = Path(entry.get("room_workspace_cwd") or "")
    for finding in findings:
        identity = finding["id"]
        prior = [row for row in fixes.values() if row.get("pr") == pr and
                 identity in row.get("finding_ids", [])]
        if not prior:
            if finding.get("repair_of"):
                raise ValueError("reconcile the missing prior correction receipt")
            continue
        if any(row.get("status") != "appended" or not row.get("direct") for row in prior):
            raise ValueError("an earlier unresolved or rejected correction owns these findings")
        remaining = {row.get("commit"): row for row in prior}
        if len(remaining) != len(prior):
            raise ValueError("reconcile duplicate correction receipts")
        cursor, target = finding.get("repair_of"), head
        proof = normalized(finding.get("proof"))
        case = normalized(finding.get("failing_case"))
        remedy = normalized(finding.get("fix"))
        if not (proof and case and remedy and cursor):
            raise ValueError("repeat repair needs independent proof, a failing case and a different fix")
        # Walk backwards by the recorded repair_of links. Check every interval for
        # author edits, excluding only the next verified desk commit itself.
        while remaining:
            if not _commit(cursor) or not _commit(target) or cursor not in remaining:
                raise ValueError("verify the latest correction and its full repair history")
            old = remaining[cursor]
            matched = [item for item in old["findings"] if item["id"] == identity]
            if len(matched) != 1 or not old.get("changed_files"):
                raise ValueError("missing prior finding or changed-file receipt")
            previous = matched[0]
            if remedy == normalized(previous.get("fix")) or (
                    proof == normalized(previous.get("proof")) and case == normalized(previous.get("failing_case"))):
                raise ValueError("no new repair evidence or strategy for this finding")
            _git(checkout, "merge-base", "--is-ancestor", cursor, target)
            # A later repair may touch a different file. Protect every file
            # already corrected at this point in the repair history.
            protected = {path for row in remaining.values() for path in row.get("changed_files") or []}
            if _git(checkout, "diff", "--no-ext-diff", "--no-textconv", "--name-only", "-z",
                    cursor, target, "--", *sorted(protected)):
                raise ValueError("the author changed a prior correction; do not reapply it")
            del remaining[cursor]
            target, cursor = old["base"], previous.get("repair_of")
        if cursor:
            raise ValueError("reconcile the missing prior correction receipt")


# Prose can identify conditions to investigate. It can never grant authority
# or change the project's formal hold and merge rules.
_DRAFT_CONDITION = re.compile(
    r"\b(?:held draft|(?:adoption|release) hold|review[ -]only|do[ -]not[ -]merge"
    r"|merge only after|held:\s*no merge|keep (?:this |the )?(?:pr |pull request )?"
    r"(?:(?:in|as) (?:a )?)?draft)\b", re.IGNORECASE)


def _draft_check(item, scope, policy, days, since):
    """Discover a due check. Only the host knows local calendar days and author activity."""
    assess = policy.get("assess_after_days") if isinstance(policy, dict) else None
    verify = policy.get("takeover_after_days") if isinstance(policy, dict) else None
    if (any(type(n) is not int for n in (assess, verify, days)) or not 0 < assess < verify
            or days < 0 or not isinstance(since, str)
            or dt.datetime.fromisoformat(since.replace("Z", "+00:00")).tzinfo is None):
        raise ValueError("Invalid draft policy or silence clock")
    if days < assess:
        return None
    # Keep the assessment stable across polls and the second threshold. A new
    # silence, author edit or different target invalidates the old assessment.
    binding = [scope, assess, verify, since, item["target_sha"], item.get("branch"), item.get("base_branch"),
               item.get("author"), item.get("title"), item.get("body")]
    raw = json.dumps(binding, separators=(",", ":"), allow_nan=False)
    return dict(assessment=hashlib.sha256(raw.encode()).hexdigest(), target_sha=item["target_sha"],
                draft_check="verify" if days >= verify else "assess")


def follow_through(project: dict, item: dict, *, entry: dict, seen: dict, queued: int,
                   held: bool, uncertain: bool, writing: bool, exhausted: bool,
                   superseded: bool, current: bool, conflict: bool, noticed: bool,
                   draft_policy: dict | None = None, silence_days: int | None = None,
                   silence_since: str | None = None) -> dict:
    """Route one open PR for observation under the host's existing desk lock.

    The host supplies policy, its own records and typed observations. A row
    identifies the responsible route and the next check. It is never permission
    to send, adopt, promote, spend a review, publish, close or merge.
    """
    forge = project["forge"]
    repo, number = item["repo"], item["number"]
    repos = forge["repositories"]
    if (not isinstance(repos, list) or not isinstance(repo, str)
            or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo)
            or repo.split("/")[0] != forge["organization"] or repos.count(repo) != 1
            or type(number) is not int or number <= 0):
        raise ValueError("PR outside the selected project")
    head, base, draft = item["head_sha"], item["base_sha"], item["is_draft"]
    signals = (held, uncertain, writing, exhausted, superseded, current, conflict, noticed)
    if (not _commit(head) or not _commit(base) or type(draft) is not bool
            or type(queued) is not int or queued < 0 or any(type(v) is not bool for v in signals)):
        raise ValueError("Incomplete PR observation")
    coordinator = entry.get("adam_agent_id")
    scope = [project["key"], repo, number, head, base, draft, entry.get("criteria_revision"),
             coordinator, entry.get("adam_workspace_id")]

    def route(owner, check, **detail):
        identity = [scope, owner, check]
        if detail:
            identity.append(detail)
        raw = json.dumps(identity, separators=(",", ":"), allow_nan=False)
        return dict(owner=owner, check=check, operation=hashlib.sha256(raw.encode()).hexdigest(),
                    head=head, base=base, draft=draft, **detail)

    host = "desk host"
    if uncertain or entry.get("adam_pending"):
        return route(host, "reconcile prior effects")
    if held or entry.get("hold") or "released" in seen:
        return route(host, "preserve hold")
    if exhausted:
        return route("decision owner", "recover review evidence within existing limits")
    if (not current or queued > 1 or (queued and entry)
            or any(row and (type(row.get("number")) is not int
                            or (row.get("repo"), row.get("number")) != (repo, number))
                   for row in (entry, seen))):
        return route(host, "reconcile forge and desk")
    if writing:
        return route("existing writer", "await current work")
    if superseded or "already_merged" in seen or "already_merged" in entry:
        return route(host, "verify disposition without closing")
    if seen.get("status") == "closed":
        return route(host, "reconcile forge and desk")
    if entry:
        if not all(isinstance(v, str) and v.strip() for v in (coordinator, entry.get("adam_workspace_id"))):
            return route(host, "reconcile original coordinator")
        owner = "existing coordinator"
        if (entry.get("head_sha") != head or entry.get("base_sha") != base
                or entry.get("draft") is not draft):
            return route(owner, "recheck revision and readiness")
        if draft:
            return route(owner, "keep review paused and check author progress")
        if entry.get("stage") == "done":
            return route(owner, "check current acceptance and merge prerequisites")
        return route(owner, "reconcile current round")
    if queued:
        return route(host, "retain existing queue entry")
    if draft and draft_policy is not None:
        # A forge may keep the historical base commit on the PR after its
        # target branch advances. Never reuse that base as a live branch tip.
        if (not _commit(item.get("target_sha"))
                or not all(isinstance(item.get(k), str) and item[k].strip()
                           for k in ("branch", "base_branch", "author", "title"))
                or item["author"] == "unknown" or not isinstance(item.get("body"), str)):
            return route(host, "reconcile forge and desk")
        if any(_DRAFT_CONDITION.search(item[k]) for k in ("title", "body")):
            return route(host, "reconcile stated draft conditions against current evidence")
        due = _draft_check(item, scope, draft_policy, silence_days, silence_since)
        if due:
            check = ("assess stalled draft relevance and author activity"
                     if due["draft_check"] == "assess" else
                     "verify stalled draft usefulness, ownership and continuation authority")
            return route(host, check, **due)
    if draft and noticed:
        return route(host, "check stalled draft relevance and original ownership")
    if conflict:
        return route("PR author", "check relevance and guarded conflict integration")
    if draft:
        return route("PR author", "verify relevance, holds and writer before resuming")
    if seen.get("baseline") is True and seen.get("status") == "open":
        return route(host, "check adoption eligibility and prior ownership")
    return route(host, "recover missing desk history")

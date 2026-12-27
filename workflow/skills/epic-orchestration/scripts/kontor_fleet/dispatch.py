"""Submit one newly admitted, routine team assignment using the native Paseo CLI.

Only the authorized placement owner invokes this command. A fleet proposal is
never a launch grant. Readiness receives no work. An ambiguous launch or send
is reconciled by identity and cannot cause a second attempt.
"""

from __future__ import annotations

import hashlib
import importlib
import json
import os
import re
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import closing
from contextvars import ContextVar
from copy import deepcopy
from datetime import datetime, timezone
from pathlib import Path

from . import continuation, direct, follow, guidance, notice, reply, supervision, verified_qa

# Only these native adapters provide independent first-turn payload evidence.
_POOL_PROVIDERS = frozenset({"codex", "claude"})
_SWITCH_REASONS = {"capacity", "handoff", "pool_exhausted"}
_SWITCH_READBACK_SECONDS = 15
_SEND_READBACK_SECONDS = 20
_SEND_READBACK_INTERVAL = 1.0
_LEAD_CORRECTION_NOTE = guidance._LEAD_CORRECTION_NOTE
_SEND_READBACK_NOTE = (
    "The work was handed to Paseo, is not confirmed yet, Kontor keeps checking, "
    "do not send it again. " + _LEAD_CORRECTION_NOTE
)
_LEAD_RESTART_NOTE = (
    "Kontor restarts this worker in the same chat after a short connection error, "
    "normally within 2 minutes; wait that long. " + _LEAD_CORRECTION_NOTE
)
_ZERO_SUB_CONTINUE = (
    "You were interrupted by a usage limit; that has been sorted out. "
    "Continue exactly where you left off."
)
_PARENT_IDENTITY_SECONDS = 10.0
_PARENT_IDENTITY_INTERVAL = 0.5
_CHECKOUT_SECONDS = 60
_CHECKOUT_TIMEOUT = (
    "The Git check took too long; the checkout was not judged; "
    "running the same command again is safe"
)
# Stay above all inner Paseo calls together; otherwise this outer limit cuts the work in the middle.
_SESSION_KEY_TIMEOUT = 180
_ENROLLMENT_FAILED = (
    "Cannot enroll this seat for recovery: supervision could not be set up for this "
    "seat, no work was sent, and running the same command again continues with the "
    "same seat."
)
_WORKER_FRESH = (
    "Archive this worker if it is yours and run the command again. A fresh worker "
    "starts then. If it belongs to another lead, use another workspace."
)
_WORKER_BUSY = (
    "This worker is still working. Wait until it finishes and run the command again."
)
_WORKER_LIMIT = (
    "This worker reached a usage limit. Archive this worker and run the command again. "
    "A fresh worker starts then."
)
_SLOW_READS_LIMIT = 180
_CHECKS_EXPIRED = (
    f"The checks took longer than {direct.MAX_AGE} seconds; nothing was sent. "
    "Run the same command again."
)
_SLOW_CHECKS_EXPIRED = (
    f"The checks took longer than {_SLOW_READS_LIMIT} seconds; nothing was sent. "
    "Run the same command again."
)
_SEAT_FALLBACK = (
    "The checks could not be completed; nothing was sent. "
    "Run the same command again."
)


class DispatchError(ValueError):
    """Placement or delivery needs reconciliation by the existing owner."""


def require(ok: object, reason: str) -> None:
    if not ok:
        raise DispatchError(reason)


def _parent_proof(parent: str) -> str:
    deadline = time.monotonic() + _PARENT_IDENTITY_SECONDS
    while True:
        try:
            return supervision.parent_identity(parent)
        except (ValueError, OSError):
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise
            time.sleep(min(_PARENT_IDENTITY_INTERVAL, remaining))


def _paseo(*args: str) -> object:
    command = ["paseo", *args, "--json"]
    try:
        return direct._query(command, timeout=continuation.read_timeout(15))
    except direct.DirectRouteError:
        # Re-read a transiently unavailable native view. Never replay an effect.
        if args[0] not in {"project", "workspace", "ls", "inspect", "logs"}:
            raise
        return direct._query(command, timeout=continuation.read_timeout(direct.MAX_AGE))


def _rows(*args: str) -> list[dict]:
    rows = _paseo(*args)
    require(isinstance(rows, list), "Expected native placement records.")
    return [direct._mapping(row) for row in rows]


# One watcher round reads the project and workspace lists once for all jobs.
# A restart never uses them: it starts its own list before each check.
_listing = ContextVar("listing", default=None)


def _listed(*args: str) -> list[dict]:
    shared = _listing.get()
    if shared is None:
        return _rows(*args)
    if args not in shared:
        shared[args] = _rows(*args)
    return shared[args]


def _fresh_listing() -> None:
    """A restart or a send never reads the round's shared lists."""
    if _listing.get() is not None:
        _listing.set(None)


_SEAT_ID = re.compile(
    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", re.IGNORECASE
)


def _seat_reason(error: BaseException, hidden: tuple[object, ...] = ()) -> str:
    """Keep a real refusal reason, without ids, paths or account names."""
    message = str(error).strip()
    secrets = tuple(item for item in hidden if isinstance(item, str) and len(item) > 3)
    if (
        not isinstance(error, ValueError)
        or not message
        or "/" in message
        or "\\" in message
        or _SEAT_ID.search(message)
        or any(item in message for item in secrets)
        or any(ord(char) < 32 for char in message)
    ):
        return _SEAT_FALLBACK
    return message


def _session_key(key: str) -> None:
    """Give the caller's own lead chat its key; never change the dispatch result."""
    try:
        completed = subprocess.run(
            ["kontor", "session", "key", key, "--as-given"],
            timeout=_SESSION_KEY_TIMEOUT,
            check=False,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        for stream in (completed.stdout, completed.stderr):
            line = next((part.strip() for part in stream.splitlines() if part.strip()), "")
            if line:
                print(line, file=sys.stderr)
                break
    except Exception:
        pass


def _sha(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def _named_place(place, settings):
    if "paseo_project" not in settings:
        return place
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
    return dict(place, project_name=name)


def _placement(placement):
    common = {"project_id", "workspace_id", "cwd", "commit", "task", "expires_at"}
    epic, ticket = common | {"epic"}, common | {"ticket_topic"}
    bases = (
        epic,
        ticket,
        epic | {"instruction_digest"},
        ticket | {"instruction_digest"},
        epic | {"qa_bundle", "qa_digest"},
        ticket | {"qa_bundle", "qa_digest"},
        epic | {"aud_bundle", "aud_digest"},
        ticket | {"aud_bundle", "aud_digest"},
    )
    return guidance._fields(
        placement,
        *(schema for base in bases for schema in (base, base | {"previous_host_file"})),
    )


def _resolved_place(placement, settings):
    place = _placement(placement)
    return _named_place(place, settings)


def _verified_bundle(place: dict) -> bool:
    return verified_qa.bundle_role(place) is not None


def _check_verified_qa(place: dict) -> None:
    """Recheck the owner pin and clean exact linked checkout before an effect."""
    if not _verified_bundle(place):
        return
    try:
        verified_qa.require_pin(place)
        verified_qa.checkout(
            Path(place["cwd"]), place["commit"], timeout=_CHECKOUT_SECONDS
        )
    except ValueError as error:
        reason = str(error)
        if reason == "Checkout read timed out.":
            raise DispatchError(_CHECKOUT_TIMEOUT + ".") from None
        if reason in ("Checkout or branch changed.", "Checkout is not clean."):
            raise DispatchError("Checkout changed. Preserve work.") from None
        raise DispatchError(reason) from None


def _checkout_changed_reason(place):
    command = ["git", "--no-optional-locks", "-C", str(place["cwd"])]
    try:
        branch = subprocess.check_output(
            command + ["rev-parse", "--abbrev-ref", "HEAD"],
            timeout=15,
            stderr=subprocess.DEVNULL,
        ).decode().strip()
    except (OSError, subprocess.SubprocessError):
        return "The checkout could not be verified"
    if branch == "HEAD":
        return "The checkout has no branch"
    try:
        head = subprocess.check_output(
            command + ["rev-parse", "HEAD"],
            timeout=15,
            stderr=subprocess.DEVNULL,
        ).decode().strip()
    except (OSError, subprocess.SubprocessError):
        return "The checkout could not be verified"
    if head != place["commit"]:
        return "The checkout is at the wrong commit"
    return "The checkout could not be verified"


def _require_clean_checkout(place):
    if _verified_bundle(place):
        _check_verified_qa(place)
        return
    try:
        _, status = continuation.snapshot(place, timeout=_CHECKOUT_SECONDS)
    except Exception as error:
        reason = str(error)
        if isinstance(error, subprocess.TimeoutExpired) or reason == "Checkout read timed out.":
            message = _CHECKOUT_TIMEOUT
        elif reason == "Checkout or branch changed.":
            message = _checkout_changed_reason(place)
        elif reason == "Active Git operation.":
            message = "The checkout has an active Git operation"
        elif reason == "Unresolved index.":
            message = "The checkout has an unresolved index"
        elif reason == "Inherited Git checkout override.":
            message = "The checkout has an inherited Git override"
        else:
            message = "The checkout could not be verified"
        raise DispatchError(f"{message}; nothing was started.") from None
    if status != hashlib.sha256(b"").hexdigest():
        raise DispatchError("The checkout is not clean; nothing was started.")


def _probe_text(title):
    return title + "\nPlacement check only. No tools or task effects. Reply READY and end this turn."


def _workspace(place: dict) -> None:
    topic = place.get("ticket_topic")
    project = place.get("project_name") or ("DESK • TICKETS" if topic else "ESW • " + place["epic"])
    space = "TSW • " + place["task"]
    if topic:
        require(project == "DESK • TICKETS", "Standalone ticket needs the Tickets desk.")
    projects = [r["projectId"] for r in _listed("project", "ls") if r.get("name") == project]
    require(projects == [place["project_id"]], "Project identity changed.")
    rows = [
        r
        for r in _listed("workspace", "ls")
        if r.get("project") == project and (
            r.get("name") == space or (topic and str(r.get("name")).startswith(space + " • "))
        )
    ]
    require(
        len(rows) == 1
        and rows[0].get("name") == (space + " • " + topic if topic else space)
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
    if _verified_bundle(place):
        _check_verified_qa(place)
        return
    command = ["git", "-C", place["cwd"], "--no-optional-locks"]
    try:
        head = subprocess.check_output(
            command + ["rev-parse", "HEAD"], timeout=_CHECKOUT_SECONDS
        )
        if "instruction_digest" in place:
            data = subprocess.check_output(
                command + ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all"],
                timeout=_CHECKOUT_SECONDS,
            )
            dirty = continuation.work_changes(place, data)
        else:
            dirty = subprocess.check_output(
                command + ["status", "--porcelain"], timeout=_CHECKOUT_SECONDS
            )
    except subprocess.TimeoutExpired:
        raise DispatchError(_CHECKOUT_TIMEOUT + ".") from None
    except (OSError, ValueError, subprocess.SubprocessError):
        raise DispatchError("Cannot verify the assigned checkout.") from None
    require(
        head.decode().strip() == place["commit"] and not dirty,
        "Checkout changed. Preserve work.",
    )


def _deadline(place: dict, reason: str = "Placement window expired.") -> None:
    expiry = datetime.strptime(place["expires_at"], "%Y-%m-%dT%H:%M:%SZ").replace(
        tzinfo=timezone.utc
    )
    require(datetime.now(timezone.utc) < expiry, reason)


def _has_reservation(project: str, goal: str) -> bool:
    try:
        path = guidance._state_file(project, create=False)
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
            if not db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
            ).fetchone():
                return False
            return db.execute("SELECT 1 FROM dispatch WHERE goal=?", (goal,)).fetchone() is not None
    except (OSError, sqlite3.Error):
        return False


def _kept_hosts(project: str, host: Path) -> Path:
    """One private folder per source path, so a different host file never matches."""
    root = guidance._state_file(project, create=False).parent / "hosts"
    return root / hashlib.sha256(str(host.absolute()).encode()).hexdigest()


def _started_host(project: str, goal: str, host: Path) -> Path:
    """Return the host copy that watched work started with, without any write."""
    try:
        ledger = guidance._state_file(project, create=False)
        with closing(sqlite3.connect(ledger.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
            row = db.execute("SELECT request FROM supervised WHERE goal=?", (goal,)).fetchone()
        started = Path(json.loads(row[0])["host"]) if row else host
        return started if started.parent == _kept_hosts(project, host) else host
    except (OSError, sqlite3.Error):
        return host


def _keep_host(project: str, goal: str, host: Path) -> Path:
    """Bind new work to a private copy of its host file.

    An assignment is bound to the exact host bytes. A later account change must
    reach new work only and leave running work with the file it started with.
    """
    started = _started_host(project, goal, host)
    if started != host:
        return started
    require(not host.is_symlink() and host.is_file(), "Select a regular host configuration file.")
    data = host.read_bytes()
    folder = _kept_hosts(project, host)
    kept = folder / (hashlib.sha256(data).hexdigest() + ".yml")
    if not os.path.lexists(kept):
        if _has_reservation(project, goal):
            return host  # An earlier version started this work with the original path.
        for path in (folder.parent, folder):
            path.mkdir(mode=0o700, exist_ok=True)
            info = path.lstat()
            require(
                stat.S_ISDIR(info.st_mode)
                and info.st_uid == os.getuid()
                and not info.st_mode & 0o077,
                "Expected a private host folder.",
            )
        with tempfile.TemporaryDirectory(dir=folder) as staging:
            draft = Path(staging) / kept.name
            draft.write_bytes(data)
            draft.chmod(0o400)
            os.replace(draft, kept)
    require(not kept.is_symlink() and kept.read_bytes() == data, "The kept host copy changed.")
    return kept


def _observed_state(rows) -> dict:
    """Validate the ledger envelope on both passive read surfaces."""
    require(len(rows) == 1 and isinstance(rows[0][1], str), "No unique pending assignment.")
    revision, body = rows[0]
    state = direct._mapping(json.loads(body, object_pairs_hook=direct._unique))
    require(
        type(revision) is int
        and revision > 0
        and type(state.get("revision")) is int
        and state["revision"] == revision
        and state.get("phase")
        in ("placing", "capacity", "sending", "accepted", "checking", "resuming", "superseded")
        and isinstance(state.get("attempts"), list)
        # A veto before the first native placement removes the sole proposal.
        and (state["attempts"] or state["phase"] == "capacity")
        and all(isinstance(item, dict) for item in state["attempts"]),
        "Unknown assignment reservation.",
    )
    return state


def _read_state(project: str, goal: str, observe: bool = False) -> dict:
    if observe:
        # No writer transaction, schema bootstrap or migration on passive reads.
        try:
            path = guidance._state_file(guidance._sha(project), create=False)
            # Let SQLite own every ledger descriptor and honor the live writer's locks.
            with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
                require(
                    db.execute(
                        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
                    ).fetchone(),
                    "No pending effect to observe.",
                )
                rows = db.execute(
                    "SELECT revision, body FROM dispatch WHERE goal=?", (goal,)
                ).fetchmany(2)
        except FileNotFoundError:
            raise DispatchError("No pending effect to observe.") from None
        except (OSError, sqlite3.Error):
            raise DispatchError("Cannot read the existing assignment ledger.") from None
        return _observed_state(rows)
    with guidance._history(project) as db:
        db.execute("""CREATE TABLE IF NOT EXISTS dispatch (
            goal TEXT PRIMARY KEY, revision INTEGER NOT NULL, body TEXT NOT NULL)""")
        row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
        return json.loads(row[0]) if row else {"revision": 0, "attempts": []}


def _save(project: str, goal: str, state: dict, phase: str, *, watch=None, accepting=None) -> None:
    """A compare-and-set before each effect. Do not hold a transaction over the network."""
    revision = state["revision"]
    state.update(phase=phase, revision=revision + 1)
    # Never queue a validated continuation behind another writer. On contention
    # the last durable phase remains checking and the next owner revalidates.
    with guidance._history(project, wait=phase != "resuming" and accepting is None) as db:
        if accepting is not None:
            # A slow native admission must not commit after settlement or revocation.
            before, check_owner = accepting
            _check_pending(db, goal, before["slot"], before)
            check_owner()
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
            if "review_binding" in state:
                supervision.protect_review(db)
        elif phase == "sending" and "review_binding" in state:
            # The acknowledgment must join the original reservation without
            # recreating a watch withdrawn during the transport call.
            reply._registered(db, goal, state["recovery"]["watch"])
        if phase == "placing" and watch:
            # Undo only the enrollment made by this unissued reservation.
            require(
                supervision.withdraw(db, goal, expected=watch) == 1,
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
            held = db.execute("SELECT goal FROM slots WHERE slot=?", (state["slot"],)).fetchone()
            if not revision and state.get("attempts") and (reuse := state["attempts"][-1].get("reuse")):
                require(
                    _previous(db, state["slot"], reuse["agent_id"])[1] == reuse["previous"],
                    "Previous seat holder changed.",
                )
            if held and held[0] != goal:
                require(
                    not supervision.pending_review(db, held[0]),
                    "A pending review holds this checkout.",
                )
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


def _last_seat(project, state, labels, seats):
    """A host refresh cannot make a known occupant disappear."""
    with guidance._history(project, wait=False) as db:
        rows = db.execute(
            """SELECT d.goal, d.body FROM dispatch d
               JOIN pins p ON d.goal=p.goal_id JOIN results r USING(assignment_id)
               WHERE json_extract(d.body,'$.slot')=?
                 AND json_extract(d.body,'$.seat_scope') IS NOT NULL
               ORDER BY r.sequence DESC""",
            (state["slot"],),
        )
        for goal, body in rows:
            old = direct._mapping(json.loads(body, object_pairs_hook=direct._unique))
            attempt = old["attempts"][-1]
            if old["seat_scope"] == state["seat_scope"] or (
                old.get("seat_placement") and old["seat_placement"] == state.get("seat_placement")
            ):
                return guidance._text(attempt["agent_id"])
            if "seat_placement" in old:
                continue
            # A legacy checkout may also host other roles. Prove this one
            # from the original label commitment. This only blocks vacancy,
            # never grants reuse across a different policy or placement.
            physical = (attempt.get("reuse") or {}).get("labels") or dict(
                labels, operation=goal, attempt=attempt["nonce"], guidance=attempt["level"]
            )
            if guidance._hash(physical) != old.get("seat_labels"):
                # The original fleet digest may have changed too. The
                # native label set can prove the old role, never vacancy.
                matches = [s for s in seats if s.get("id") == attempt["agent_id"]]
                require(len(matches) == 1, "Reconcile the missing legacy occupant.")
                physical = direct._mapping(matches[0].get("labels"))
                require(guidance._hash(physical) == old.get("seat_labels"),
                        "Reconcile changed legacy labels.")
            if physical.get("role") == labels["role"]:
                return guidance._text(attempt["agent_id"])
    return None


def _previous(db, slot, agent):
    """Check the last use of this seat and the current checkout holder separately."""
    require(
        db.execute(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('slots','supervised')"
        ).fetchone() == (2,),
        "No enrolled predecessor for this seat.",
    )
    holder = db.execute(
        """SELECT s.goal,d.revision,r.evidence_hash
           FROM slots s JOIN dispatch d ON s.goal=d.goal JOIN pins p ON s.goal=p.goal_id
           JOIN results r USING(assignment_id)
           WHERE s.slot=? AND NOT EXISTS (SELECT 1 FROM supervised WHERE goal=s.goal)""",
        (slot,),
    ).fetchone()
    require(
        holder and not supervision.pending_review(db, holder[0]),
        "Reconcile the checkout holder and its watcher.",
    )
    # Another role can have completed work on the same branch since this
    # seat was last used. Never skip its newest settlement to find a proof.
    row = db.execute(
        """SELECT d.goal,d.revision,d.body,p.assignment_id,p.prompt_hash,r.evidence_hash,r.outcome
           FROM dispatch d JOIN pins p ON d.goal=p.goal_id JOIN results r USING(assignment_id)
           WHERE json_extract(d.body,'$.slot')=? AND
                 json_extract(d.body,'$.attempts[#-1].agent_id')=?
           ORDER BY r.sequence DESC LIMIT 1""",
        (slot, agent),
    ).fetchone()
    require(
        row and row[-1] in ("verified", "failed")
        and not db.execute("SELECT 1 FROM supervised WHERE goal=?", (row[0],)).fetchone(),
        "Reconcile the previous assignment and its watcher.",
    )
    goal, revision, body, assignment, prompt, result, outcome = row
    previous = direct._mapping(json.loads(body, object_pairs_hook=direct._unique))
    require(
        previous.get("slot") == slot and previous.get("revision") == revision
        and previous.get("phase") == "accepted" and previous.get("seat_scope")
        and not any(k in previous for k in ("review_required", "review_binding", "initiator"))
        and previous.get("reply_proof") and previous.get("attempts")
        and previous.get("watch_intent") == (previous.get("recovery") or {}).get("watch")
        and previous.get("watch_intent"),
        "Previous assignment has no reusable terminal proof.",
    )
    attempt = _effective(previous)
    proof = previous["reply_proof"]
    latest = (previous["recovery"]["attempts"] or [attempt])[-1]
    require(
        proof.get("goal_id") == goal and proof.get("scope") == previous["scope"]
        and proof.get("assignment_id") == attempt["assignment_id"] == assignment
        and prompt == attempt["prompt_hash"]
        and proof.get("input_id") == latest.get("accepted_id")
        and proof.get("reviewer", {}).get("native_id") == attempt["agent_id"]
        and proof.get("return_readback_sha256") == guidance._hash(
            {k: v for k, v in proof.items() if k != "return_readback_sha256"}
        ),
        "Previous assignment identity changed.",
    )
    return previous, guidance._hash([holder, goal, revision, assignment, result, outcome, body])


def _seat_host(data, pin):
    """Only unrelated providers' serving lists and aliases may differ."""
    try:
        host = direct._mapping(direct.load_settings(data))
        accounts = direct._mapping(host["provider_accounts"])
        selected = direct._mapping(accounts[pin["account"]])
        family = direct._name(selected["provider"])
        if direct._name(selected["native_alias"]) != pin["provider"]:
            return None
        kept = {}
        for name, raw in accounts.items():
            route = direct._mapping(raw)
            shared = (direct._name(route["provider"]) == family
                      or direct._name(route["native_alias"]) == pin["provider"])
            kept[name] = route if shared else {
                k: v for k, v in route.items() if k not in ("serves", "native_alias")
            }
        return guidance._hash(dict(host, provider_accounts=kept))
    except (KeyError, ValueError, RecursionError, direct.yaml.YAMLError):
        # No compatibility claim for a partial or non-canonical document.
        return None


def _compatible(previous, state, pin, legacy, scope):
    if previous["seat_scope"] == state["seat_scope"]:
        return True
    current = state.get("seat_host")
    if not current:
        return False
    if previous.get("seat_host"):
        return (previous.get("seat_placement") == state.get("seat_placement")
                and previous["seat_host"] == current)
    # A pre-upgrade scope committed to the entire host. A retained original
    # can prove that commitment, never select a route or change the grant.
    if not legacy:
        return False
    source = Path(legacy)
    require(source.is_absolute() and not source.is_symlink() and source.is_file()
            and source.stat().st_size <= 1024 * 1024, "Require the previous host snapshot.")
    original = source.read_bytes()
    return (scope(hashlib.sha256(original).hexdigest()) == previous["seat_scope"]
            and _seat_host(original, pin) == current)


def _reuse(project, state, seat, pin, legacy, scope):
    """Keep the physical identity. No assignment rights or proof transfer with it."""
    with guidance._history(project, wait=False) as db:
        previous, key = _previous(db, state["slot"], seat["id"])
    prior = _effective(previous)
    require(
        previous["seat_labels"] == guidance._hash(seat["labels"])
        and prior["agent_id"] == seat["id"]
        and all(prior[k] == pin[k] for k in ("provider", "account", "model", "effort", "mode"))
        and _compatible(previous, state, pin, legacy, scope),
        "Existing seat belongs to a different owner, role or route.",
    )
    proof = previous["reply_proof"]
    anchor = {k: proof[k] for k in (
        "input_id", "input_sha256", "message_id", "result_sha256",
        "session_sha256", "turn_id", "first", "through", "terminal_footer_sha256",
    )}
    for key_name in ("terminal_commit_sha256", "rechecked_sha256"):
        if key_name in proof:
            anchor[key_name] = guidance._sha(proof[key_name])
    return dict(
        previous=key, anchor=anchor, labels=seat["labels"], title=previous["seat_title"],
        checkout=previous["recovery"]["checkout"], message_id=str(uuid.uuid4()),
        agent_id=seat["id"],
    )


def _working(seat: dict) -> bool:
    """A starting, running or waiting worker may not be archived or replaced."""
    if seat.get("status") in ("initializing", "running"):
        return True
    waiting = seat.get("waitingOn")
    if type(waiting) is int and waiting != 0:
        return True
    work = seat.get("backgroundWork")
    if isinstance(work, dict):
        return any(
            type(work.get(key)) is int and work[key] > 0
            for key in ("runningCount", "count")
        )
    return isinstance(work, list) and bool(work)


def _never_sent(state: dict) -> bool:
    """An order was never issued while this placement stayed before sending."""
    return (
        state.get("phase") in ("placing", "capacity")
        and not any(
            isinstance(attempt, dict) and "accepted_id" in attempt
            for attempt in state.get("attempts", [])
        )
    )


def _settled(project, state, seat, pin, owner, goal):
    """The worker's newest job is settled and matches this lead and route."""
    with guidance._history(project, wait=False) as db:
        rows = (
            db.execute(
                """SELECT goal, body FROM dispatch
                   WHERE goal != ?
                     AND json_extract(body,'$.slot')=?
                     AND json_extract(body,'$.attempts[#-1].agent_id')=?
                   ORDER BY rowid DESC""",
                (goal, state["slot"], seat["id"]),
            ).fetchall()
            if db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
            ).fetchone()
            else []
        )
        for previous_goal, body in rows:
            previous = direct._mapping(json.loads(body, object_pairs_hook=direct._unique))
            result = db.execute(
                """SELECT p.assignment_id, p.prompt_hash, r.outcome
                   FROM dispatch d JOIN pins p ON d.goal=p.goal_id
                   JOIN results r USING(assignment_id)
                   WHERE d.goal=? ORDER BY r.sequence DESC LIMIT 1""",
                (previous_goal,),
            ).fetchone()
            if _never_sent(previous):
                if result is None:
                    raise DispatchError(
                        f"Job {previous_goal} was never sent. The lead must run the "
                        "command of that job again, or record it as failed."
                    )
                if result[2] == "failed":
                    # A recorded failure for an order that was never issued does
                    # not displace the worker's previous settled job.
                    continue
                raise DispatchError(_WORKER_FRESH)
            if result is None:
                raise DispatchError(f"Record the result of job {previous_goal} first.")
            require(result[2] in ("verified", "failed"), _WORKER_FRESH)
            prior = _effective(previous)
            parent = prior.get("parent_input")
            require(
                previous.get("phase") == "accepted"
                and previous.get("parent_delivery") is True
                and result[0] == prior.get("assignment_id")
                and result[1] == prior.get("prompt_hash")
                and isinstance(parent, dict)
                and parent.get("owner") == owner
                and all(
                    prior.get(k) == pin[k]
                    for k in ("account", "provider", "model", "effort", "mode")
                ),
                _WORKER_FRESH,
            )
            return
        raise DispatchError(_WORKER_FRESH)


def _same_checkout(place, reuse):
    checkout, status = continuation.snapshot(place)
    require(
        checkout == reuse["checkout"] and status == _sha(""),
        "The settled seat's checkout changed.",
    )


def _interval(rows, anchor):
    """Keep actual preceding input and final reply, then every later event."""
    start, end = anchor["input_id"], anchor["message_id"]
    matches = [(i, row) for i, row in enumerate(rows) if row.get("messageId") in (start, end)]
    require(len(matches) == 2, "Previous turn is missing or ambiguous.")
    (i, user), (j, final) = matches
    require(
        user.get("type") == "user_message" and user.get("messageId") == start
        and _sha(guidance._text(user.get("text"))) == anchor["input_sha256"]
        and final.get("type") == "assistant_message" and final.get("messageId") == end
        and _sha(guidance._text(final.get("text"))) == anchor["result_sha256"]
        and not any(reply.peer(r) or r.get("type") in ("user_message", "provider_switch")
                    for r in rows[i + 1:j]),
        "Predecessor timeline changed.",
    )
    return [user, *rows[j:]]


def _reuse_ready(info, rows, attempt):
    require(
        info["Status"] == "idle" and info["placement_unchanged"] and len(rows) == 2
        and rows == _interval(rows, attempt["reuse"]["anchor"]),
        "Reconcile activity on the retained seat.",
    )
    return "ready"


def _send_reused(place, attempt, title, prompt, release):
    reuse = attempt["reuse"]
    anchor = reuse["anchor"]
    expiry = datetime.fromisoformat(attempt["send_expiry"])
    require(_sha(prompt) == attempt["prompt_hash"], "Reused assignment changed.")
    operation = dict(
        step="resume", title=title, labels=reuse["labels"], predecessor=anchor,
        nextInput=reuse["message_id"], messageId=reuse["message_id"], text=prompt,
        workspace=place["workspace_id"], cwd=place["cwd"],
        source={k: attempt[k] for k in ("provider", "model", "mode", "effort")},
        session=anchor["session_sha256"], seq=anchor["through"],
        priorInput=anchor["input_id"], last=anchor["result_sha256"], error=None,
        expiry=int(expiry.timestamp() * 1000),
    )
    return continuation._native(attempt, operation, reserve=lambda: release)


def _send_ready(place, attempt, check, owner, release):
    correction = attempt["correction"]
    expiry = datetime.strptime(place["expires_at"], "%Y-%m-%dT%H:%M:%SZ").replace(
        tzinfo=timezone.utc
    )
    operation = dict(
        step="ready",
        titleHash=correction["title"],
        labels=correction["labels"],
        owner=owner,
        messageId=correction["message_id"],
        text=check,
        workspace=place["workspace_id"],
        cwd=place["cwd"],
        source={k: attempt[k] for k in ("provider", "model", "mode", "effort")},
        expiry=int(expiry.timestamp() * 1000),
    )
    return continuation._native(attempt, operation, reserve=lambda: release)


def _newest_closed(project, place: dict, seats: list[dict]) -> dict:
    """Return the closed seat holding the newest job in this workspace."""
    slot = guidance._hash([place["project_id"], place["workspace_id"]])
    path = guidance._state_file(project, create=False)
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
        rows = db.execute(
            "SELECT json_extract(body,'$.attempts[#-1].agent_id') FROM dispatch "
            "WHERE json_extract(body,'$.slot')=? ORDER BY rowid DESC",
            (slot,),
        ).fetchall()
    by_id = {seat.get("id"): seat for seat in seats}
    for (agent,) in rows:
        if agent in by_id:
            return by_id[agent]
    return seats[0]


def _stopped_agents(project: str | None) -> set[str]:
    if not project:
        return set()
    try:
        path = guidance._state_file(project, create=False)
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
            rows = db.execute("SELECT body FROM dispatch").fetchall()
    except (OSError, sqlite3.Error, ValueError):
        return set()
    stopped = set()
    for (body,) in rows:
        if not isinstance(body, str):
            continue
        try:
            state = json.loads(body)
        except (TypeError, ValueError):
            continue
        if not isinstance(state, dict):
            continue
        for attempt in state.get("attempts") or []:
            if (isinstance(attempt, dict)
                    and isinstance(attempt.get("stopped_id"), str)
                    and attempt["stopped_id"]
                    and isinstance(attempt.get("agent_id"), str)):
                stopped.add(attempt["agent_id"])
    return stopped


def _vacant(
    place: dict,
    role: str,
    failed: set[str],
    ready: str | None = None,
    *,
    expected: str = "idle",
    allow_reuse=False,
    lookup=None,
    allow_correction=False,
    project: str | None = None,
) -> dict | None:
    duplicate = (
        "This workspace has more than one worker with this role. "
        "Archive those you no longer need and run the command again."
    )
    candidate = None
    correction = []
    seats = _rows("ls", "-g", "--background")
    known = lookup(seats) if lookup else None
    stopped = _stopped_agents(project)
    if known:
        matches = [seat for seat in seats if seat.get("id") == known]
        require(
            len(matches) == 1 and matches[0].get("workspaceId") == place["workspace_id"]
            and direct._mapping(matches[0].get("labels")).get("role") == role,
            "Known occupant changed or disappeared. Reconcile its placement.",
        )
    for seat in seats:
        if seat.get("workspaceId") != place["workspace_id"]:
            continue
        labels = direct._mapping(seat.get("labels"))
        status = seat.get("status")
        if status == "error" and seat.get("id") in stopped:
            continue
        if allow_correction and labels.get("role") == role:
            correction.append(seat)
            continue
        if ready and seat.get("id") == ready and status == expected:
            continue
        if status == "closed":
            continue
        if seat.get("id") in failed and status in {"failed", "error"}:
            continue
        if allow_reuse and labels.get("role") == role and status == "idle":
            require(candidate is None, "Multiple existing seats for this role.")
            candidate = seat
            continue
        require(
            labels.get("role") != role and status == "idle",
            "An existing seat needs reuse or reconciliation.",
        )
    if correction:
        active = [seat for seat in correction if seat.get("status") != "closed"]
        if active:
            require(len(active) == 1, duplicate)
            selected = active[0]
            require(not _working(selected), _WORKER_BUSY)
            if not (
                ready and selected.get("id") == ready
                and selected.get("status") == expected
            ):
                require(selected.get("status") == "idle", _WORKER_FRESH)
        else:
            matched = [
                seat for seat in correction
                if ready and seat.get("id") == ready and seat.get("status") == expected
            ]
            require(len(matched) <= 1, duplicate)
            selected = matched[0] if matched else _newest_closed(project, place, correction)
            require(not _working(selected), _WORKER_BUSY)
            require(
                type(selected.get("waitingOn")) is int and selected["waitingOn"] == 0,
                _WORKER_FRESH,
            )
        candidate = selected
    return candidate


def _parent_input(row, owner):
    """Read Paseo's structured delivery, never the rendered tool text."""
    message = direct._mapping(row.get("agentMessage"))
    sender = direct._mapping(message.get("sender"))
    match = re.fullmatch(
        r"paseo-agent-message:([a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})",
        guidance._text(row.get("callId")),
    )
    require(
        match and row.get("type") == "tool_call" and row.get("name") == "agent_message"
        and row.get("status") == "completed" and row.get("error") is None
        and message.get("event") == "message" and sender.get("id") == owner
        and sender.get("serverId") is None,
        "Unconfirmed parent delivery.",
    )
    return dict(type="parent_input", messageId=match[1], text=guidance._text(message.get("text")))


def _inspect(
    place: dict, attempt: dict, labels: dict, title: str, owner: str | None
) -> tuple[dict, list[dict]]:
    """Check full native identity, session labels and the timeline independently."""
    _workspace(place)
    reuse = attempt.get("reuse")
    correction = attempt.get("correction")
    if reuse:
        labels = reuse["labels"]
    elif correction:
        labels = correction["labels"]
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
        and (_sha(guidance._text(info.get("Name"))) == reuse["title"]
             if reuse else
             _sha(guidance._text(info.get("Name"))) == correction["title"]
             if correction else info.get("Name") == title)
        and info.get("Cwd") == place["cwd"]
        and info.get("Archived") is False
        and info.get("ParentAgentId") == owner,
        "Native session mismatch.",
    )
    if "closed" in (seat.get("status"), info.get("Status")):
        require(
            seat.get("status") == info.get("Status") == "closed"
            and not seat.get("archivedAt")
            and type(seat.get("waitingOn")) is int
            and seat["waitingOn"] == 0,
            "Unconfirmed closed session.",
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
    info["full_log_page"] = len(timeline["items"]) == 1000
    rows = [direct._mapping(row) for row in timeline["items"]]
    rows = continuation.settle([row for row in rows if row.get("type") != "reasoning"])
    require(all(r.get("type") != "parent_input" for r in rows), "Unexpected input type.")
    if correction:
        start = next(
            (
                i for i, row in enumerate(rows)
                if row.get("type") == "tool_call"
                and row.get("name") == "agent_message"
                and row.get("callId") == "paseo-agent-message:" + correction["message_id"]
            ),
            None,
        )
        require(start is not None, "Readiness message missing.")
        rows = rows[start:]
    # Only a prospective watched placement can reserve a parent delivery.
    # Never infer a new reservation while reconciling work already sent.
    if (attempt.get("parent_probe") and "ready_id" not in attempt
            and "parent_input" not in attempt and rows and reply.peer(rows[0])):
        attempt["parent_input"] = dict(owner=owner, id=str(uuid.uuid4()))
    if parent := attempt.get("parent_input"):
        require(owner and owner == parent["owner"] and not reuse, "Parent changed.")
        rows = [_parent_input(r, owner) if reply.peer(r) else r for r in rows]
        require(
            rows and rows[0]["type"] == "parent_input"
            and (len(rows) < 3 or (
                rows[2]["type"] == "parent_input" and rows[2]["messageId"] == parent["id"]
            )),
            "Unexpected parent delivery.",
        )
    if reuse:
        rows = _interval(rows, reuse["anchor"])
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


def _probe(info: dict, rows: list[dict], check: str, provider: str | None = None) -> str:
    """Only an exact failed, work-free readiness exchange may exclude an account."""
    require(
        len(rows) in (2, 3)
        and rows[0].get("type") in reply.INPUT_TYPES
        and rows[0].get("text") == check
        and guidance._text(rows[0].get("messageId"))
        and rows[1].get("type") == "assistant_message",
        "Placement is not settled.",
    )
    answer = guidance._text(rows[1].get("text")).strip()
    status = info.get("Status")
    if len(rows) == 3:
        require(
            rows[2].get("type") == "plugin" and rows[2].get("pluginId") == "zerosub"
            and rows[2].get("kind") == "zerosub-switch"
            and continuation.quota_notice(provider or info.get("Provider"), status, rows[1]),
            "Placement is not settled.",
        )
        return "capacity"
    if status == "idle" and answer == "READY":
        return "ready"
    if status == "error" and re.fullmatch(
        r"(?:Insufficient Balance|Quota exceeded|Rate limit exceeded|Provider unavailable|Model retired)"
        r"(?: \(request_id: [A-Za-z0-9_-]+\))?",
        continuation.error_text(answer).strip(),
        re.IGNORECASE,
    ):
        return "capacity"
    if status in ("idle", "error") and continuation.quota_notice(
        provider or info.get("Provider"), status, rows[1]
    ):
        return "capacity"
    if status == "error" and answer.startswith("[System Error] ") and continuation.transport_error(
        continuation.error_text(answer), provider or info.get("Provider")
    ):
        return "stopped"
    raise DispatchError("No verified capacity refusal. Reconcile this seat.")


def _pooled(attempt, policy):
    # Native capability lists cannot attest exhaustion of a shared account
    # family. Retain its owner's fence until that evidence is available.
    for raw in direct._mapping(policy.get("domains", {})).values():
        domain = direct._mapping(raw)
        accounts = direct._names(domain.get("accounts", []))
        if attempt["account"] in accounts and (
            domain.get("provider") == "claude" or len(accounts) > 1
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
    if "ancestors" in proof:
        changing.add("ancestors")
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
    if "ancestors" in proof:
        older = proof["ancestors"].split("\n")
        ids = [proof["generation"], proof["previous_generation"], proof["proof_id"], *older]
        require(
            len(set(ids)) == len(ids) and all(re.fullmatch(r"[0-9a-f]{32}", k) for k in ids),
            "Invalid capacity lineage.",
        )
    _check_freshness(proof)
    return dict(
        scope=guidance._hash({k: proof[k] for k in set(proof) - changing}),
        **{k: proof[k] for k in changing},
    )


def active_capacity_pins(config_dir: Path, account: str) -> set[str]:
    """Prune collector history using the existing owner ledger. Never grant a retry."""
    try:
        project, _ = guidance._config(config_dir)
        path = guidance._state_file(project, create=False)
    except FileNotFoundError:
        return set()
    try:
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
            if not db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='slots'"
            ).fetchone():
                return set()
            active = set()
            for body, slot in db.execute(
                """SELECT body, slot FROM dispatch JOIN slots USING(goal)
                   WHERE NOT EXISTS (SELECT 1 FROM pins JOIN results USING(assignment_id)
                                     WHERE goal_id=dispatch.goal)"""
            ):
                state = direct._mapping(json.loads(body, object_pairs_hook=direct._unique))
                if state.get("phase") not in ("capacity", "placing", "sending") or state.get("slot") != slot:
                    continue
                # A placement veto can restore the preceding refusal. Preserve
                # that pin as well as the current ready or reserved generation.
                for item in reversed(state["attempts"]):
                    if item["account"] != account:
                        continue
                    if "capacity_pin" in item:
                        active.add(item["capacity_pin"]["generation"])
                    if item.get("refusal_id"):
                        break
            return active
    except (sqlite3.Error, TypeError, KeyError, ValueError) as exc:
        raise DispatchError("Capacity reservation history unavailable.") from exc


def _descendant(pinned, fresh):
    """Only a live, continuously owned collector can carry earlier pins."""
    return (fresh["previous_generation"] == pinned["generation"]
            or pinned["generation"] in fresh.get("ancestors", "").splitlines())


def _own_pin(proof):
    """Do not copy other assignments' retained pins into this ledger."""
    return {k: v for k, v in proof.items() if k != "ancestors"}


def _uplift(previous, fresh, attempts):
    """Only an increase first witnessed after this exact refusal can reopen it."""
    if fresh is None or not previous.get("refused_at"):
        return False
    old = previous["capacity_pin"]
    return (
        fresh["scope"] == old["scope"]
        and _descendant(old, fresh)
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
    if fresh is None:
        return False
    return _own_pin(fresh) == _own_pin(pinned) or (
        all(
            fresh[k] == pinned[k]
            for k in ("scope", "generation", "generation_at", "previous_generation")
        )
        and fresh["proof_id"] != pinned["proof_id"]
        and _utc(fresh["observed_at"]) > _utc(pinned["observed_at"])
    )


def _reserved_capacity(pinned, fresh):
    """A verified increase can refresh the same unsent seat. Never launch another."""
    return _same_capacity(pinned, fresh) or (
        fresh is not None
        and fresh["scope"] == pinned["scope"]
        and _descendant(pinned, fresh)
        and fresh["proof_id"] != pinned["proof_id"]
        and _utc(pinned["observed_at"]) < _utc(fresh["generation_at"])
    )


def _effective(state):
    original = state["attempts"][-1]
    for step in reversed((state.get("recovery") or {}).get("attempts", [])):
        if "switch" in step:
            return {**original, **step["switch"]["target"]}
    return original


def _usage_limit(state, info, rows):
    attempts = state.get("attempts") or []
    if not attempts or not rows:
        return False
    provider = _effective(state).get("provider")
    recovery = state.get("recovery") or {}
    if (
        len(rows) >= 2
        and rows[-1].get("type") == "plugin"
        and rows[-1].get("pluginId") == "zerosub"
        and rows[-1].get("kind") == "zerosub-switch"
        and recovery.get("zerosub")
        and provider in _POOL_PROVIDERS
        and info.get("Status") in ("idle", "error")
        and continuation.quota_notice(provider, info["Status"], rows[-2])
    ):
        return True
    return (
        info.get("Status") == "error"
        and rows[-1].get("type") == "assistant_message"
        and continuation.quota_notice(provider, "error", rows[-1])
    )


def _lead_follow_limit(state, info, rows):
    """The usage-limit follow-up rule also covers a watched connection failure."""
    if _usage_limit(state, info, rows):
        return True
    attempts = state.get("attempts") or []
    if not attempts or not rows:
        return False
    recovery = state.get("recovery") or {}
    resumed = recovery.get("attempts") or []
    if resumed and isinstance(resumed[-1], dict) and resumed[-1].get("reason") == "transport":
        return True
    last = continuation.closing(info.get("Status"), rows, _effective(state).get("provider"))
    if last is continuation.CUT_OFF:
        return True
    if info.get("Status") != "error" or rows[-1].get("type") != "assistant_message":
        return False
    text = rows[-1].get("text")
    return (
        isinstance(text, str)
        and text.startswith("[System Error] ")
        and continuation.transport_error(
            continuation.error_text(text), _effective(state).get("provider")
        )
    )


def _allows_descendant(reason, state, info, rows):
    return (
        reason in ("transport", "pool_exhausted")
        or _usage_limit(state, info, rows)
    )


def _recovery_descendant(recovery):
    attempts = (recovery or {}).get("attempts") or []
    if not attempts:
        return False
    record = attempts[-1]
    if "allow_descendant" in record:
        return record["allow_descendant"] is True
    return record.get("reason") in ("transport", "pool_exhausted")


def _registered_parent(state):
    attempts = state.get("attempts") or []
    if not attempts:
        return None
    parent = attempts[-1].get("parent_input")
    if isinstance(parent, dict) and isinstance(parent.get("owner"), str) and parent["owner"]:
        return parent
    return None


def _lead_messages(rows, state, attempt):
    parent = _registered_parent(state)
    if parent is None or not isinstance(attempt, dict):
        return []
    baseline = {parent.get("id"), attempt.get("ready_id"), attempt.get("accepted_id")}
    for record in (state.get("recovery") or {}).get("attempts", []):
        if not isinstance(record, dict):
            continue
        if isinstance(record.get("accepted_id"), str):
            baseline.add(record["accepted_id"])
        if isinstance(record.get("switch"), dict):
            baseline.add(record["switch"].get("id"))
    messages = []
    seen = set()
    for row in rows:
        if row.get("type") != "parent_input":
            continue
        identity = row.get("messageId")
        if identity in baseline or identity in seen:
            continue
        seen.add(identity)
        messages.append(guidance._text(row.get("text")))
    return messages


def _correlate(
    state, rows, receipt, place, title, accept, *, running, limit=False, lead_follow=False
):
    """Only our reserved continuation may explain another native work input."""
    if any(reply.peer(item) for item in rows[3:]):
        receipt.update(status="later_input")
        return None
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
            item.get("type") not in reply.INPUT_TYPES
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
            # A native admission read can be unavailable until the turn is
            # idle. Never let that mask a conflicting CLI read, even if the
            # next page again ends with the expected input.
            if record is resumes[-1]:
                parent = _registered_parent(state)
                for row in rows[index + 1 :]:
                    kind = row.get("type")
                    if kind == "provider_switch":
                        receipt.update(status="later_input")
                        return None
                    if kind in reply.INPUT_TYPES and not continuation.own_input(row) and not (
                        kind == "parent_input"
                        and parent is not None
                        and (limit or lead_follow)
                    ):
                        receipt.update(status="later_input")
                        return None
            prior = next(
                (row for row in reversed(rows[:index]) if row.get("type") in reply.INPUT_TYPES),
                None,
            )
            try:
                if (
                    not re.fullmatch(r"resume-[a-f0-9]{32}", record["nonce"])
                    or prior is None
                    or resume["prior_input"] != prior.get("messageId")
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
                elif running and "initiator" in state and record is resumes[-1]:
                    # Native admission needs an idle tail. Keep the reserved
                    # input pending while the caller listens for its event.
                    receipt.update(status="resume_unconfirmed")
                    return None
                # Recheck the active segment even after an earlier observation
                # accepted it. An older segment has its own sealed admission.
                if record is resumes[-1]:
                    proof = continuation.native_resume(_effective(state), place, title, record)
                    if "accepted_id" in record and proof != resume["admission"]:
                        raise ValueError("Changed native turn.")
                    resume["admission"] = proof
            except (OSError, ValueError, KeyError, TypeError):
                if running and "initiator" in state:
                    receipt.update(status="history_unconfirmed")
                else:
                    receipt.update(status="resume_unconfirmed")
                return None
        if switch and "accepted_id" not in record:
            # Native admission requires an idle assistant tail. Leave the
            # reservation intact so we can listen before the turn finishes.
            if running:
                receipt.update(status="switch_unconfirmed")
                return None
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
            accept()
            receipt.update(state)
        seen.add(identity)
        cursor = index + 1
    parent = _registered_parent(state)
    for row in rows[cursor:]:
        kind = row.get("type")
        if kind not in reply.INPUT_TYPES or continuation.own_input(row):
            continue
        if not (limit or lead_follow):
            receipt.update(status="later_input")
            return None
        if kind == "parent_input":
            if parent is None:
                receipt.update(status="later_input")
                return None
            continue
        # ZeroSub's exact continuation text is only allowed after a proven usage limit.
        if not limit:
            receipt.update(status="later_input")
            return None
        text = row.get("text")
        if not isinstance(text, str) or text.strip() != _ZERO_SUB_CONTINUE:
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


def _guard_work(place, attempt, info, rows, recovery, pool=None, *, allow_descendant=False):
    if not info["placement_unchanged"]:
        raise DispatchError("Seat changed or permission pending.")
    if _verified_bundle(place):
        allow_descendant = False
    anchor, work = continuation.snapshot(place, allow_descendant=allow_descendant)
    require(anchor == recovery["checkout"], "Checkout identity changed.")
    last_input = next(
        (row.get("messageId") for row in reversed(rows)
         if row.get("type") in reply.INPUT_TYPES),
        None,
    )
    require(
        isinstance(last_input, str) and bool(last_input.strip()),
        "Missing continuation input.",
    )
    own = [row.get("messageId") for row in rows if continuation.own_input(row)]
    extra = {"own": own} if own else {}
    if pool:
        session, seq = continuation.session(
            place, attempt, info["Status"], rows[-2], last_input, pool, **extra
        )
    else:
        last = continuation.closing(info["Status"], rows, attempt["provider"])
        session, seq = continuation.session(
            place, attempt, info["Status"], last, last_input, **extra
        )
    require(
        session == recovery["session"] and seq > (recovery["attempts"] or [recovery])[-1]["seq"],
        "Session or queue changed.",
    )
    return work, seq


def _closed_reply(
    project, fields, place, state, labels, check, info, rows, *, sealed=False, read_result=None
):
    """Read one registered original exchange. Never persist acceptance on its own."""
    recovery = state.get("recovery") or {}
    watch = recovery.get("watch")
    require(
        state["phase"] in ("sending", "accepted")
        and (state["phase"] == "accepted") == ("accepted_id" in state["attempts"][-1])
        and watch
        and watch == state.get("watch_intent")
        and recovery.get("attempts") == []
        and "checkpoint_proof" not in state
        and info["Status"] == "closed"
        and info["placement_unchanged"]
        and rows
        and rows[-1].get("type") == "assistant_message"
        and not any(row.get("type") in ("plugin", "provider_switch") for row in rows)
        and not guidance._text(rows[-1].get("text")).startswith("[System Error] ")
        and not continuation.checkpoint(fields, rows[-1])
        and not continuation.quota_notice(state["attempts"][-1]["provider"], "idle", rows[-1]),
        "No original closed-session reply.",
    )
    # A lost send acknowledgment leaves no accepted_id. Reuse the CLI
    # correlation on a copy until the SDK proves the same committed turn.
    attempt = dict(state["attempts"][-1])
    title = (
        info["Name"]
        if "reuse" in attempt or "correction" in attempt
        else fields["brief"].splitlines()[0]
    )
    shadow = dict(state, attempts=[*state["attempts"][:-1], attempt])
    observed = _observe(shadow, info, rows, check, place, title, lambda: None)
    require(observed["status"] == "accepted", "Unconfirmed original input.")
    saved = state.get("reply_proof")
    if sealed:
        require(
            saved
            and rows[-1].get("messageId") == saved["message_id"]
            and _sha(rows[-1]["text"]) == saved["result_sha256"],
            "Original review changed.",
        )
    request = reply._registration(project, fields["goal_id"], watch)
    guidance._sha(request.get("grant"))
    proof = reply.proof(
        state,
        attempt,
        place,
        title,
        labels,
        None if sealed else rows,
        review_probe=check if sealed else None,
        read_result=read_result,
        closed=True,
    )
    require(state.get("reply_proof", proof) == proof, "Native reply changed.")
    return proof


def _listenable(state, status, events, *, issuing=False):
    recovery = state.get("recovery")
    if not recovery:
        return False
    steps = recovery["attempts"]
    if "initiator" not in state and not (issuing and reply.watched_resume(state)):
        return status == "accepted" and recovery.get("watch") and not steps
    if any("switch" in step for step in steps):
        return False
    if status == "accepted":
        return True
    # _correlate validates the full prefix and reserved resume before
    # returning pending. Never listen on the previous input if it is absent.
    return (
        status == "resume_unconfirmed" and state["phase"] == "resuming"
        and steps and "resume" in steps[-1] and len(events) > steps[-1]["offset"]
    )


def _turn_status(state, current, events, place, title, *, issuing=False, check_title=None):
    # An idle read can prove admission. Commit it only on final readback.
    check = _probe_text(title if check_title is None else check_title)
    seen = _observe(deepcopy(state), current, events, check, place, title, lambda: None)
    if current.get("Status") == "running" and _listenable(
        state, seen["status"], events, issuing=issuing
    ):
        return "running"
    return {"reply_candidate": "idle", "interrupted": "interrupted"}.get(seen["status"], "stop")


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
    retain,
    *,
    owner,
    observe=False,
    single=False,
    scan_until=None,
    authorize=lambda: None,
    terminal=None,
    parent_watched=False,
    side_work=False,
):
    """Follow the existing input and resume proven interruptions, never an unknown effect."""
    attempt = _effective(state)
    goal = fields["goal_id"]
    recovery = state.get("recovery")
    brief_title = fields["brief"].splitlines()[0]
    title = (
        info["Name"]
        if "reuse" in attempt or "correction" in attempt
        else brief_title
    )
    pending_until = None
    rechecked = None
    just_issued = False
    issued_event = False
    stopped = None
    guarded = enabled and not observe and "initiator" in state

    def accept():
        new_assignment = (
            not observe
            and state.get("phase") == "sending"
            and not (state.get("recovery") or {}).get("attempts")
        )
        # An observer may correlate new evidence in its private readback only.
        if guarded:
            _save(project, goal, state, "accepted", accepting=(before_read, authorize()))
        elif not observe:
            _save(project, goal, state, "accepted")
        if new_assignment and not side_work:
            try:
                _session_key(place["epic"] if "epic" in place else place["task"])
            except Exception:
                pass

    def recheck_turn():
        # The current input is already reserved. No new input or placement
        # can inherit its live completion, even if a later read looks normal.
        nonlocal stopped
        authorize(observing=True)
        current, events = _inspect(place, attempt, labels, title, owner)
        status = _turn_status(
            state,
            current,
            events,
            place,
            title,
            issuing=single,
            check_title=brief_title if "correction" in attempt else None,
        )
        authorize(observing=True)
        if status in ("running", "idle"):
            return status
        stopped = current, events
        return "interrupted" if guarded and status == "interrupted" else "stop"

    while True:
        if not observe and "initiator" in state:
            authorize()
        if info.get("Status") == "closed":
            # Closed is never an idle seat, a trigger or a live event source.
            try:
                require(
                    terminal is None and (not observe or "reply_proof" in state),
                    "Only the registered observer may recover a missing proof.",
                )
                proof = _closed_reply(project, fields, place, state, labels, check, info, rows)
            except (OSError, ValueError, KeyError, TypeError, AttributeError):
                held = dict(state, status="history_unconfirmed")
                held.pop("reply_proof", None)
                return held
            retain(proof)
            return dict(
                state,
                status="reply_observed",
                message_id=proof["input_id"],
                reply_hash=proof["result_sha256"],
                reply_proof=proof,
            )
        before_read = deepcopy(state) if guarded else None
        receipt = _observe(state, info, rows, check, place, title, accept)
        if guarded and terminal and (
            receipt["status"] != "reply_candidate" or _remaining(place, attempt) <= 0
        ):
            return {**receipt, "status": "history_unconfirmed"}
        checkpoint = state.get("checkpoint_proof")
        if "checkpoint_proof" in state and (
            not isinstance(checkpoint, dict)
            or "reply_proof" in state
            or receipt["status"] != "reply_candidate"
            or not continuation.checkpoint(fields, rows[-1])
        ):
            return {**receipt, "status": "history_unconfirmed"}
        if "reply_proof" in state:
            # A late change cannot turn an already observed reply into a recovery order.
            receipt.pop("reply_proof", None)
            if receipt["status"] != "reply_candidate":
                return {**receipt, "status": "history_unconfirmed"}
        missing_start = (
            receipt["status"] in {"uncertain", "history_unconfirmed"}
            and info.get("full_log_page")
            and not observe
        )
        if (
            (receipt["status"] == "later_input" or missing_start)
            and "reuse" not in attempt
            and info["placement_unchanged"]
            and info.get("Status") == "idle"
            and not terminal
            and state["phase"] in ("sending", "accepted")
            and recovery
            and recovery.get("watch")
            and not recovery["attempts"]
            and not recovery.get("zerosub")
        ):
            # A later conversation is never a continuation order. Only preserve
            # the original native completion, with no action on subsequent work.
            try:
                proof = reply.before_next_input(
                    state,
                    attempt,
                    place,
                    title,
                    labels,
                    rows,
                    fields,
                    probe=check if missing_start else None,
                )
            except (OSError, ValueError, KeyError, TypeError, AttributeError):
                return receipt
            receipt.update(status="reply_observed", message_id=proof["input_id"])
        pool = None
        if (
            recovery
            and recovery.get("zerosub")
            and attempt["provider"] in _POOL_PROVIDERS
            and receipt["status"] in ("accepted", "interrupted", "reply_candidate")
        ):
            offset = next(
                i for i in reversed(range(len(rows))) if rows[i]["type"] in reply.INPUT_TYPES
            )
            if any(
                row.get("type") == "plugin" and row.get("pluginId") == "zerosub"
                for row in rows[offset + 1 : -1]
            ):
                # A later message cannot settle an in-flight or uncertain pool operation.
                return {**receipt, "status": "held", "reason": "pool_changed"}
            if receipt["status"] == "reply_candidate" and continuation.quota_notice(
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
        if receipt["status"] == "reply_candidate":
            try:
                requested = continuation.checkpoint(fields, rows[-1])
                proof = reply.proof(
                    state, attempt, place, title, labels, rows, terminal=terminal,
                    guarded_final=guarded and not requested,
                    issuing_final=issued_event and not requested,
                )
                require(state.get("reply_proof", proof) == proof, "Native reply changed.")
                if checkpoint is not None:
                    require(
                        checkpoint["observation"] == proof
                        and checkpoint["watch"] == recovery["watch"] == state["watch_intent"]
                        and checkpoint["seq"] == proof["through"]
                        and checkpoint["history"] == guidance._hash(rows)
                        and (checkpoint["work"], checkpoint["seq"])
                        == _guard_work(
                            place, attempt, info, rows, recovery,
                            allow_descendant=False if _verified_bundle(place)
                            else _recovery_descendant(recovery),
                        ),
                        "Checkpoint changed.",
                    )
            except (OSError, ValueError, KeyError, TypeError, AttributeError):
                return {**receipt, "status": "history_unconfirmed"}
            if requested:
                receipt.update(status="checkpoint")
            else:
                receipt.update(status="reply_observed")
        status = receipt["status"]
        if status == "reply_observed" and recovery and recovery["attempts"]:
            try:
                work, _ = _guard_work(
                    place, attempt, info, rows, recovery,
                    allow_descendant=False if _verified_bundle(place)
                    else _recovery_descendant(recovery),
                )
                receipt["worktree_changed"] = work != recovery["attempts"][-1]["work"]
            except (OSError, ValueError):
                receipt.update(status="held", reason="continuation_readback")
        if receipt["status"] == "reply_observed":
            if guarded:
                # Proof and checkout reads can race a stop or independent settlement.
                authorize(observing=True)
                if _remaining(place, attempt) <= 0:
                    return {**receipt, "status": "history_unconfirmed"}
            retain(proof)
            return dict(
                {**receipt, **state},
                revision=state["revision"],
                reply_hash=proof["result_sha256"],
                reply_proof=proof,
            )
        if "reply_proof" in state:
            return {**receipt, "status": "history_unconfirmed"}
        if not enabled:
            # Only the watcher that actually issued this continuation may
            # listen once for its live completion. Never wait on an idle scan
            # or issue a second effect from the resulting observation.
            # Native admission can require an idle assistant tail. Listen
            # against the reserved input now, then prove admission and the
            # terminal event together on readback before retaining a result.
            if (
                just_issued
                and status in {"accepted", "resume_unconfirmed", "switch_unconfirmed"}
                and info["placement_unchanged"]
                and info.get("Status") == "running"
                and _remaining(place, attempt) > 0
            ):
                just_issued = False
                authorize()
                window = continuation.SWITCH_WAIT if "switch" in recovery["attempts"][-1] else 10
                options = {}
                if scan_until is not None and reply.watched_resume(state):
                    # Spend only this scan's remaining observation time. A
                    # single subscription survives periodic authority checks.
                    window = scan_until - time.monotonic()
                    options["recheck"] = recheck_turn
                terminal = reply.wait(
                    state, attempt, labels, rows, min(window, _remaining(place, attempt)),
                    place=place, title=title, **options,
                )
                if terminal and _remaining(place, attempt) > 0:
                    authorize()
                    issued_event = True
                    info, rows = _inspect(place, attempt, labels, title, owner)
                    continue
            # A repaired interruption may reach its first requested checkpoint.
            # Seal the observation for the next scan without planning another send.
            if not (single and terminal and status == "checkpoint"):
                return receipt
        if (
            not single
            and not parent_watched
            and status in {"accepted", "uncertain", "resume_unconfirmed", "switch_unconfirmed"}
            and info["placement_unchanged"]
            and info.get("Status") == "running"
        ):
            # A passive scan never waits or subscribes. A foreground owner can
            # reattach only while the exact reserved turn is still running.
            continuous = not observe and _listenable(state, status, rows)
            if continuous:
                if _remaining(place, attempt) <= 0:
                    return receipt
                authorize(observing=True)
                terminal = reply.wait(
                    state, attempt, labels, rows, _remaining(place, attempt), recheck=recheck_turn
                )
                authorize(observing=True)
                if stopped:
                    # Reconcile the actual interruption or conflicting input.
                    info, rows = stopped
                    stopped = terminal = None
                    continue
            else:
                if recovery and not terminal and not observe:
                    terminal = reply.wait(state, attempt, labels, rows, _remaining(place, attempt))
                if terminal is None and not _wait_turn(info, place, attempt):
                    return receipt
            if terminal and _remaining(place, attempt) <= 0:
                return {**receipt, "status": "history_unconfirmed"}
            info, rows = _inspect(place, attempt, labels, title, owner)
            if (terminal or continuous) and info.get("Status") == "running":
                # A failed stream cannot start a blind wait or another subscription.
                return {**receipt, "status": "history_unconfirmed"}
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
        _fresh_listing()
        offset = next(i for i in reversed(range(len(rows))) if rows[i]["type"] in reply.INPUT_TYPES)
        last = rows[-2] if pool else continuation.closing(info["Status"], rows, attempt["provider"])
        silent = last is continuation.CUT_OFF
        reason = continuation.trigger(
            fields,
            "error" if silent else info["Status"],
            rows[offset + 1 :] + ([last] if silent else []),
            cwd=place["cwd"],
            pool=attempt["provider"] if pool else None,
            provider=attempt["provider"],
        )
        if reason is None:
            return receipt
        if "review_binding" in state:
            # A formal association identifies one exact input, session and turn.
            # A continuation cannot supply its verdict or inherit this review.
            return {**receipt, "status": "held", "reason": "review_interrupted"}
        switching = reason in _SWITCH_REASONS
        if switching and not recovery.get("switch_policy"):
            return receipt
        if reason == "provider_exit" and attempt["provider"] != "codex":
            return receipt
        previous = recovery["attempts"]
        allow_descendant = (
            False if _verified_bundle(place) else _allows_descendant(reason, state, info, rows)
        )
        restart = False
        try:
            before = guidance._hash(rows)
            if checkpoint is None:
                work, seq = _guard_work(
                    place, attempt, info, rows, recovery, pool,
                    allow_descendant=allow_descendant,
                )
            else:
                work, seq = checkpoint["work"], checkpoint["seq"]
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
            # Preserve a witnessed turn before slow route or native planning.
            # This is neither a completed assignment nor permission to send.
            if (
                status == "checkpoint"
                and checkpoint is None
                and recovery.get("watch")
                and "terminal_event_sha256" in proof
            ):
                require(proof["through"] == seq, "Checkpoint sequence changed.")
                checkpoint = dict(
                    observation=proof, watch=recovery["watch"], history=before, work=work, seq=seq
                )
                retain(proof, checkpoint=checkpoint)
            if not enabled:
                return {**receipt, **state}
            if checkpoint is not None:
                authorize()
            # A confirmed capacity failure can change provider only under the
            # original binding. Re-read ownership and history after resolution.
            failure_text = last["text"]
            failed = {a["agent_id"] for a in state["attempts"][:-1]}

            def recheck():
                require(
                    {s["id"] for s in _native(goal)}
                    == (
                        failed
                        if "reuse" in attempt or "correction" in attempt
                        else failed | {attempt["agent_id"]}
                    ),
                    "Ambiguous operation.",
                )
                _vacant(
                    place,
                    fields["role"],
                    failed,
                    ready=attempt["agent_id"],
                    expected=info["Status"],
                    allow_correction="correction" in attempt,
                    project=project,
                )
                latest, events = _inspect(place, attempt, labels, title, owner)
                require(
                    latest["Status"] == info["Status"]
                    and guidance._hash(events) == before
                    and _guard_work(
                        place, attempt, latest, events, recovery, pool,
                        allow_descendant=allow_descendant,
                    ) == (work, seq),
                    "New evidence appeared. Reconcile again.",
                )

            # Distinguish new reservations from legacy records even if a field goes missing.
            nonce = ("" if switching else "resume-") + os.urandom(16).hex()
            leads = _lead_messages(rows, state, attempt)
            lead_follow = bool(leads) and not switching
            instruction_text = continuation.instruction(
                receipt,
                nonce,
                brief=fields["brief"] if switching else None,
                leads=leads if switching and leads else None,
                lead_follow=lead_follow,
            )
            skipped = set()
            slow_started = time.monotonic()
            while True:
                recheck()
                route, target, renewed, refresh_route = renew(
                    reason, failure_text, skipped
                )
                route()
                require(_remaining(place, attempt) > 0, "Expired continuation.")
                valid_until = renewed["receipt"]["body"]["selected_validity"]["valid_until"]
                record = dict(
                    nonce=nonce,
                    reason=reason,
                    route_id=route_id,
                    work=work,
                    before=before,
                    offset=len(rows),
                    prompt_hash=_sha(instruction_text),
                    seq=seq,
                    trigger_hash=guidance._hash(rows[-1]),
                    allow_descendant=allow_descendant,
                )
                until = min(place["expires_at"], attempt["send_expiry"], valid_until)
                deadline = datetime.strptime(until, "%Y-%m-%dT%H:%M:%SZ").replace(
                    tzinfo=timezone.utc
                )
                error = last["text"]
                transport = dict(
                    id=str(uuid.uuid4()),
                    prior_input=rows[offset]["messageId"],
                    last=_sha(error),
                    error=None
                    if info["Status"] == "idle"
                    else _sha(continuation.error_text(error)),
                    session=recovery["session"],
                    expiry=int(deadline.timestamp() * 1000),
                )
                if not switching:
                    if silent:
                        transport["silent"] = True
                    if lead_follow:
                        record["lead_follow"] = True
                    record["resume"] = transport
                    break
                record["brief"] = fields["brief"]
                if leads:
                    record["leads"] = leads
                source = {
                    k: attempt[k] for k in ("provider", "model", "mode", "effort", "account")
                }
                record["switch"] = dict(transport, source=source, target=target)
                if pool:
                    record["switch"]["pool"] = pool
                try:
                    record["switch"]["intent"] = continuation.native_switch(
                        attempt, place, title, record, "plan"
                    )
                except continuation.DestinationUnavailable:
                    if target["provider"] in skipped:
                        return {**receipt, "status": "held", "reason": "native_switch_preflight"}
                    skipped.add(target["provider"])
                    continue
                except (OSError, ValueError):
                    # Planning is read-only. A transient local RPC failure must not
                    # strand the foreground caller. Start again with a fresh native
                    # observation and recheck every fence before reserving. A watcher
                    # already gets its next observation on the following tick.
                    if (
                        not single
                        and rechecked != state["revision"]
                        and _remaining(place, attempt) > 0
                    ):
                        rechecked = state["revision"]
                        authorize()
                        info, rows = _inspect(place, attempt, labels, title, owner)
                        restart = True
                        break
                    return {**receipt, "status": "held", "reason": "native_switch_preflight"}
                except (TypeError, KeyError):
                    return {**receipt, "status": "held", "reason": "native_switch_preflight"}
                try:
                    require(
                        continuation.snapshot(place, allow_descendant=allow_descendant)
                        == (recovery["checkout"], work),
                        "Work changed.",
                    )
                    route()
                except (OSError, TypeError, KeyError, ValueError):
                    return {**receipt, "status": "held", "reason": "native_switch_preflight"}
                break
        except (ValueError, OSError):
            if silent:  # Not proven: nothing changes for this job.
                return {**receipt, "status": "accepted"}
            return {**receipt, "status": "held", "reason": "continuation_preflight"}
        if restart:
            continue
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
            latest = refresh_route()
            valid_until = latest["receipt"]["body"]["selected_validity"]["valid_until"]
            until = min(place["expires_at"], attempt["send_expiry"], valid_until)
            deadline = datetime.strptime(until, "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=timezone.utc
            )
            expiry = int(deadline.timestamp() * 1000)
            if switching:
                record["switch"]["expiry"] = expiry
            else:
                record["resume"]["expiry"] = expiry
            require(
                time.monotonic() - slow_started <= _SLOW_READS_LIMIT,
                _SLOW_CHECKS_EXPIRED,
            )
        except Exception:
            _save(project, goal, state, "accepted")
            raise
        # Persist the intent immediately before the effect. From this point
        # an interrupted call is ambiguous and may only be reconciled.
        reserved = False

        def withdraw():
            # Only a proven pre-call refusal may remove an intent. Compare
            # the full reservation, revision, slot and lease in one transaction.
            # A busy ledger vetoes release immediately. Only this cleanup of a
            # known unsent operation can wait for an unrelated writer.
            with guidance._history(project) as db:
                _check_pending(db, goal, state["slot"], state)
                if "initiator" in state:
                    authorize(lease_only=True)
                require(previous[-1] is record, "Continuation changed.")
                previous.pop()
                if checkpoint is not None:
                    state["checkpoint_proof"] = checkpoint
                state.update(phase="accepted", revision=state["revision"] + 1)
                db.execute(
                    "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
                    (state["revision"], json.dumps(state, sort_keys=True), goal),
                )

        def reserve():
            nonlocal reserved
            require(
                time.monotonic() - slow_started <= _SLOW_READS_LIMIT,
                _SLOW_CHECKS_EXPIRED,
            )
            require(
                not reserved
                and datetime.now(timezone.utc) < deadline
                and continuation.snapshot(place, allow_descendant=allow_descendant)
                == (recovery["checkout"], work),
                "Native continuation preconditions changed.",
            )
            confirm_hold()
            authorize()
            require(datetime.now(timezone.utc) < deadline, "Expired continuation.")
            previous.append(record)
            state.pop("checkpoint_proof", None)
            _save(project, goal, state, "resuming")

            def confirm():
                require(
                    time.monotonic() - slow_started <= _SLOW_READS_LIMIT,
                    _SLOW_CHECKS_EXPIRED,
                )
                require(
                    continuation.snapshot(place, allow_descendant=allow_descendant)
                    == (recovery["checkout"], work),
                    "Work changed.",
                )
                if _verified_bundle(place):
                    require(
                        time.monotonic() - slow_started <= _SLOW_READS_LIMIT,
                        _SLOW_CHECKS_EXPIRED,
                    )
                _release_guarded(project, goal, state, authorize)
                confirm_hold()
                # The last checkout and authorization reads can exhaust the budget.
                require(
                    time.monotonic() - slow_started <= _SLOW_READS_LIMIT,
                    _SLOW_CHECKS_EXPIRED,
                )
                require(datetime.now(timezone.utc) < deadline, "Continuation expired.")

            try:
                confirm()
            except Exception:
                withdraw()
                raise
            reserved = True
            return confirm  # Recheck cancellation after the final native read.

        pending_until = None
        terminal = None
        outcome = None
        try:
            if switching:
                outcome = continuation.native_switch(
                    attempt, place, title, record, "switch", reserve=reserve
                )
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
            withdraw()
            return {**state, "status": "held", "reason": "changed_before_send"}
        attempt = _effective(state)
        info, rows = _inspect(place, attempt, labels, title, owner)
        if single:
            just_issued = reserved
            enabled = False


def _observe(state, info, rows, check, place, title, accept) -> dict:
    """Accepted is not completed. Never infer non-delivery from a missing callback."""
    attempt = state["attempts"][-1]
    sends = [item for item in rows if item.get("type") in reply.INPUT_TYPES]
    receipt = {**state, "status": "uncertain"}
    if (
        len(sends) >= 2
        and len(rows) >= 3
        and rows[0] == sends[0]
        and rows[2] == sends[1]
        and rows[1].get("type") == "assistant_message"
        and (
            ("reuse" in attempt and sends[1].get("messageId") == attempt["reuse"]["message_id"]
             and rows[:2] == _interval(rows[:2], attempt["reuse"]["anchor"]))
            or ("reuse" not in attempt and guidance._text(rows[1].get("text")).strip() == "READY"
                and sends[0].get("text") == check)
        )
        and sends[0].get("messageId") == attempt["ready_id"]
        and _sha(guidance._text(sends[1].get("text"))) == attempt["prompt_hash"]
        and guidance._text(sends[1].get("messageId"))
        and sends[1]["messageId"] != attempt["ready_id"]
    ):
        message_id = sends[1]["messageId"]
        if state.get("review_required") and state.get("review_input") != message_id:
            return {**receipt, "status": "history_unconfirmed"}
        if "accepted_id" not in attempt:
            attempt["accepted_id"] = message_id
            accept()
        require(attempt["accepted_id"] == message_id, "Accepted message identity changed.")
        receipt.update(state, status="accepted", message_id=message_id)
        if not info["placement_unchanged"]:
            pending = state["phase"] == "resuming" and (state.get("recovery") or {}).get(
                "attempts", []
            )
            receipt.update(
                status="switch_unconfirmed" if pending and "switch" in pending[-1] else "held"
            )
        elif _correlate(
            state,
            rows,
            receipt,
            place,
            title,
            accept,
            running=info.get("Status") == "running",
            limit=_usage_limit(state, info, rows),
            lead_follow=_lead_follow_limit(state, info, rows),
        ) is None:
            return receipt
        elif (
            info.get("Status") == "idle"
            and rows[-1].get("type") == "assistant_message"
            and not guidance._text(rows[-1].get("text")).startswith("[System Error] ")
        ):
            receipt.update(status="reply_candidate")
        elif info.get("Status") == "error" or continuation.closing(
            info.get("Status"), rows, _effective(state).get("provider")
        ) is continuation.CUT_OFF:
            receipt.update(status="interrupted")
    elif "accepted_id" in attempt:
        receipt.update(status="history_unconfirmed", message_id=attempt["accepted_id"])
    return receipt


def _send(agent: str, prompt: str, release) -> None:
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "prompt"
        path.write_text(prompt, encoding="utf-8")
        release()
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
    _fresh_listing()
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


def _policy(path: Path, binding: str, role: str, *, live: bool = True) -> dict:
    """Only a check of retained work may omit the live leadership activation."""
    try:
        settings = direct._delivery(path)
        require(
            direct._single(binding)
            and (binding.startswith("team/") or settings.get("recovery_scope") == "fleet")
            and direct._mapping(settings.get("roles")).get(binding) == role,
            "This role is not enabled for direct delivery.",
        )
        if live and binding.startswith("leadership/"):
            direct._leadership_root(path, binding, hashlib.sha256(direct._fleet_bytes(path)).hexdigest())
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


def _fleet_observers() -> tuple[object | None, object | None]:
    """Resolve optional trusted fleet observers from the installed adapter."""
    try:
        module = importlib.import_module("asma_cli.fleet_reserves")
    except ImportError:
        return None, None
    route_held = getattr(module, "route_held", None)
    latest_capacity = getattr(module, "latest_capacity", None)
    return (
        route_held if callable(route_held) else None,
        latest_capacity if callable(latest_capacity) else None,
    )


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
    bind_review=None,
    review_target=None,
    latest_capacity=None,
    route_held=None,
    side_work=False,
):
    """Optionally bind an existing review owner after readiness, before any work send."""
    if review_target is not None:
        require(
            callable(review_target) and bind_review is not None,
            "Owner notices require an explicit review.",
        )
    if bind_review is not None:
        # Peer messages project as tool calls and lack the required native
        # input commitment. Never hide the sender to force a user message.
        require(not os.environ.get("PASEO_AGENT_ID"), "Peer review transport unavailable.")
        require(
            callable(bind_review) and require_watch and not observe,
            "A formal review requires a supervised reservation.",
        )
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    project = guidance._config(path)[0]
    goal = fields["goal_id"]
    observers = dict(latest_capacity=latest_capacity, route_held=route_held)
    if observe:
        host = _started_host(project, goal, host)
        return _dispatch(
            path, host, binding, assignment, placement, unavailable, excluded, check_handoff,
            lease=None, side_work=side_work,
        )
    require(
        not require_watch or supervise,
        "Watcher enrollment requires supervision; nothing was started.",
    )
    lease = (project, goal)
    with supervision.owner(project, goal) as acquired:
        require(acquired, "This assignment already has a supervisor.")
        parent = os.environ.get("PASEO_AGENT_ID")
        agent_new = bool(
            parent and bind_review is None and not _has_reservation(project, goal)
        )
        source, host = host, _keep_host(project, goal, host)

        def current_host(pin, kept, route):
            # A changed account must stop work that this caller has yet to send.
            # The watcher alone continues accepted work with its original copy.
            require(source.read_bytes() == kept.read_bytes(), "The host file changed.")
            return check_handoff(pin, kept, route)

        args = (path, host, binding, assignment, placement, unavailable, excluded, current_host)
        settings = _policy(path, binding, fields["role"])
        if not supervise or binding not in settings.get("watch_bindings", []):
            if agent_new:
                if not supervise:
                    raise DispatchError(
                        "A Paseo agent must dispatch with supervision "
                        "(--no-supervise is not allowed); nothing was started."
                    )
                raise DispatchError(
                    "Binding is not enabled for watcher enrollment; a Paseo agent "
                    "cannot dispatch unsupervised and nothing was started."
                )
            require(not require_watch, "Binding is not enabled for watcher enrollment.")
            return _dispatch(
                *args, lease=lease, supervise=supervise, side_work=side_work, **observers
            )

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
            **({"side_work": True} if side_work else {}),
        )
        grant = registration(path, binding)
        if agent_new:
            if not grant:
                raise DispatchError(
                    "Missing watcher grant for supervised dispatch; nothing was started."
                )
            try:
                parent_proof = _parent_proof(parent)
            except (ValueError, OSError):
                raise DispatchError(
                    "Cannot verify the parent Paseo agent; nothing was started."
                ) from None
            _require_clean_checkout(_resolved_place(placement, settings))
            request.update(grant=grant, parent=parent, parent_proof=parent_proof)
        elif grant:
            request["grant"] = grant
            if parent:
                try:
                    request.update(parent=parent, parent_proof=supervision.parent_identity(parent))
                except (ValueError, OSError):
                    grant = None
        require(not require_watch or grant, "Missing watcher grant or verified parent.")

        def eligible():
            return grant and registration(path, binding) == grant

        try:
            receipt = _dispatch(
                *args,
                lease=lease,
                supervise=True,
                watch=request if grant else None,
                eligible=eligible,
                require_watch=require_watch,
                bind_review=bind_review,
                review_target=review_target,
                side_work=side_work,
                **observers,
            )
        except KeyboardInterrupt:
            supervision.retire(project, goal, interrupted=request)
            raise
        if require_watch:
            # Native acceptance alone does not establish ongoing supervision.
            require(eligible(), "Watch authorization changed.")
            with guidance._history(project, wait=False) as db:
                _check_watch(db, goal, request)
        return receipt


def _correction_receipt(receipt: dict) -> dict:
    """Add only the correction sentence to a lead receipt that has no note."""
    if receipt.get("parent_delivery") is True and "note" not in receipt:
        return {**receipt, "note": _LEAD_CORRECTION_NOTE}
    return receipt


def _check_pending(db, goal, slot, state):
    require(
        db.execute(
            """SELECT 1 FROM dispatch JOIN slots USING(goal)
               WHERE goal=? AND slot=? AND revision=? AND body=? AND NOT EXISTS
               (SELECT 1 FROM pins JOIN results USING(assignment_id) WHERE goal_id=?)""",
            (goal, slot, state["revision"], json.dumps(state, sort_keys=True), goal),
        ).fetchone(),
        "Assignment settled or reservation changed.",
    )


def _release_guarded(project, goal, state, authorize):
    # Slow input checks can overlap an independent settlement. Serialize the
    # last lease and cancellation checks with a fresh read of this reservation.
    check_owner = authorize()
    with guidance._history(project, wait=False) as db:
        _check_pending(db, goal, state["slot"], state)
        if "initiator" in state:
            check_owner()
    if "initiator" in state:
        # The cancellation read can overlap a source edit. Recheck the full
        # original inputs, then confirm the reservation still stands before
        # permitting any effect.
        check_owner = authorize()
        with guidance._history(project, wait=False) as db:
            _check_pending(db, goal, state["slot"], state)
            check_owner()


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
    lease: tuple[str, str] | None,
    supervise: bool = False,
    watch=None,
    orphan=None,
    scan_until=None,
    authorize=lambda: None,
    eligible=lambda: False,
    require_watch=False,
    initiator: bytes | None = None,
    reconcile_only=False,
    witnessed=None,
    sealed_review=None,
    read_review_result=None,
    bind_review=None,
    review_target=None,
    latest_capacity=None,
    route_held=None,
    side_work=False,
) -> dict:
    """Deliver one assignment or reconcile the original native turn."""
    observe = lease is None
    require(sealed_review is None or observe, "Historical review requires observation.")
    require(
        read_review_result is None or (observe and sealed_review is not None),
        "A result reader requires the sealed review.",
    )
    supervise = supervise and not observe
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    declared = _placement(placement)
    legacy = declared.get("previous_host_file")
    if "instruction_digest" in declared:
        require(
            bind_review is None and sealed_review is None and (observe or watch)
            and re.fullmatch("[0-9a-f]{64}", declared["instruction_digest"]),
            "Pinned instructions require a watched ordinary placement.",
        )
    place = {k: v for k, v in declared.items() if k != "previous_host_file"}
    if "ticket_topic" in place:
        topic = place["ticket_topic"]
        require(
            bind_review is None and sealed_review is None and topic.isprintable()
            and len(topic) <= 120 and topic.strip() == topic and "•" not in topic,
            "Invalid standalone ticket placement.",
        )
    else:
        direct._name(place["epic"])
    goal, role = fields["goal_id"], fields["role"]
    for token in (
        role,
        place["task"],
        place["workspace_id"],
        place["project_id"],
    ):
        direct._name(token)
    require(
        re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}", goal),
        "Invalid operation ID.",
    )
    bundle_role = verified_qa.bundle_role(declared)
    if bundle_role:
        if bundle_role == "AUD":
            require(
                role == "AUD" and fields["operation"] == "evidence-audit"
                and binding.startswith("team/")
                and binding.rsplit("/", 1)[-1] in {"audit", "inspector"},
                "Verified AUD requires an ordinary team evidence-audit assignment.",
            )
        else:
            require(
                role == "QA" and fields["operation"] == "independent-verification",
                "Verified QA requires the QA independent-verification operation.",
            )
        require(
            observe or (supervise and watch),
            f"Verified {bundle_role} requires a watched supervised placement.",
        )
        require(
            bind_review is None and sealed_review is None and review_target is None,
            f"Verified {bundle_role} cannot be combined with a formal review.",
        )
        try:
            digest = verified_qa.require_pin(declared)
            line = verified_qa.directive(
                Path(declared[f"{bundle_role.lower()}_bundle"]), digest, role=bundle_role
            )
            verified_qa.checkout(
                Path(declared["cwd"]), declared["commit"], timeout=_CHECKOUT_SECONDS
            )
        except ValueError as error:
            reason = str(error)
            if reason == "Checkout read timed out.":
                raise DispatchError(_CHECKOUT_TIMEOUT + ".") from None
            if reason in ("Checkout or branch changed.", "Checkout is not clean."):
                raise DispatchError("Checkout changed. Preserve work.") from None
            raise DispatchError(reason) from None
        require(
            fields["brief"].endswith("\n" + line),
            f"Verified {bundle_role} brief must end with the exact directive line.",
        )
    title = fields["brief"].splitlines()[0]
    require(
        fields["risk"] == "routine"
        and title.startswith(f"{role} • {place['task']} • ")
        and len(title) <= 160,
        "Require a routine assignment with an exact role and task title.",
    )
    check = _probe_text(title)
    project, _ = guidance._config(path)
    require(observe or lease == (project, goal), "Assignment owner changed.")
    # The watcher and a passive reader follow work that an earlier fleet started.
    # The watch grant checks the current fleet. A new route still needs its own.
    live = not observe and orphan is None
    settings = _policy(path, binding, role, live=live)
    modes = settings["modes"]
    place = _named_place(place, settings)
    if watch:
        require(
            watch.get("goal_id") == goal and binding in settings.get("watch_bindings", []),
            "Watch scope changed.",
        )
    _, entry, policy, host_data = direct._sources(path, host)
    try:
        definition = direct._mapping(direct.load_settings(policy))
    except direct.yaml.YAMLError:
        raise DispatchError("Invalid fleet policy.") from None
    rules = direct._mapping(definition.get("rules", {}))
    independent = direct._mapping(rules.get("independent_of", {}))
    if bundle_role == "AUD" or binding in independent:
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
            guidance._config(path)[0] == project
            and _policy(path, binding, role, live=live) == settings
            and direct._sources(path, host)[1:] == (entry, policy, host_data)
            and guidance._fields(assignment, guidance._ASSIGNMENT) == fields
            and guidance._fields(placement, set(declared)) == declared
            and os.environ.get("PASEO_AGENT_ID") == (None if orphan is not None else owner),
            "Original assignment changed.",
        )

    def guard(*, lease_only=False, observing=False):
        if lease_only:
            require(initiator is not None, "Missing initiating owner.")
            return authorize(lease_only=True)
        if observing and initiator is not None:
            # The initiating caller owns its lease directly, without a watch grant.
            check_inputs()
            return _release_guarded(project, goal, state, authorize)
        recovering = state.get("phase") in ("checking", "resuming")
        if observing or recovering:
            check_inputs()
        if watch and owner:
            require(
                owner == watch.get("parent")
                and supervision.parent_identity(owner) == watch.get("parent_proof"),
                "Original parent changed.",
            )
        check_owner = authorize()
        # Enrollment stays binding even when the foreground caller did not require it.
        enrolled_recovery = recovering and "watch_intent" in state
        if bundle_role or require_watch or orphan is not None or checkpoint_watch or observing or enrolled_recovery:
            if orphan is None:
                require(eligible(), "Watch authorization changed.")
                require(
                    state.get("watch_intent") == guidance._hash(watch),
                    "Use the original watcher enrollment.",
                )
            if state.get("phase") in ("sending", "accepted", "checking", "resuming"):
                with guidance._history(project, wait=False) as db:
                    _check_watch(db, goal, watch)
                    if observing:
                        _check_pending(db, goal, slot, state)
        return check_owner

    def watched_by_parent():
        recovery = state.get("recovery") or {}
        return bool(
            owner
            and bind_review is None
            and not state.get("review_binding")
            and not state.get("review_required")
            and state.get("watch_intent")
            and recovery.get("watch") == state.get("watch_intent")
        )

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
    state = _read_state(project, goal, observe)
    terminal = None
    if witnessed is not None:
        require(initiator is not None and reconcile_only, "No recovering foreground caller.")
        if witnessed[0] == state:
            terminal = witnessed[1]
    # Keep the grant mandatory through both transport confirmations, even
    # after the reservation consumes the checkpoint in the ledger.
    checkpoint_watch = "checkpoint_proof" in state
    require("supersession_intent" not in state, "Review is undergoing owner reconciliation.")
    if state.get("review_paused"):
        require(
            observe or (orphan is not None and not supervise),
            "Paused review permits receipt reconciliation only.",
        )
    # The original caller alone can reconcile a crashed child. An observer
    # can recompute the scope from the public digest but cannot authorize it.
    if initiator is not None:
        require(
            supervise and not owner and not watch and orphan is None and not require_watch,
            "Foreground recovery cannot delegate.",
        )
        digest = hashlib.sha256(initiator).hexdigest()
        if reconcile_only:
            require(
                state.get("initiator") == digest
                and state.get("phase") in ("sending", "accepted", "checking", "resuming")
                and state.get("revision", 0) > 0,
                "No original work input to reconcile.",
            )
        else:
            require(not state["revision"], "Only a new assignment can be protected.")
            state["initiator"] = digest
        authorize()
    else:
        require(
            not reconcile_only and (observe or "initiator" not in state),
            "Only the live initiating caller can recover this assignment.",
        )
    if "initiator" in state:
        scope_fields.append(["kontor/initiator@1", state["initiator"], place["expires_at"]])
    # Older readers cannot honor required enrollment. Make them refuse this
    # scope even on rollback while a readiness probe is still outstanding.
    if state.get("watch_required") or (not state["revision"] and require_watch):
        scope_fields.append("kontor/required-watch@1")
        state["watch_required"] = True
    if bind_review is not None:
        require(
            not state["revision"] or state.get("review_required"),
            "Cannot turn an existing assignment into a review.",
        )
        state["review_required"] = True
    if review_target is not None:
        require(
            not state["revision"] or state.get("notice_required"),
            "Existing assignments cannot acquire an owner notification.",
        )
        state["notice_required"] = True
    if state.get("notice_required"):
        scope_fields.append("kontor/review-notice@1")
        if state.get("phase") in (None, "placing", "capacity") and not observe:
            require(
                review_target is not None, "Resume with the original review notification authority."
            )
    if state.get("review_required"):
        scope_fields.append("kontor/review-owner@1")
        if state.get("phase") in (None, "placing", "capacity") and not observe:
            require(bind_review is not None, "Resume with the original review owner.")
    # Only prospective watches may recognize repaired final turns. A
    # rollback cannot silently reinterpret their observation contract.
    if state.get("watch_rechecks") is True or (
        not state["revision"] and watch and not state.get("review_required")
    ):
        state["watch_rechecks"] = True
        scope_fields.append("kontor/watch-rechecks@1")
    if state.get("parent_delivery") or (
        not state["revision"] and watch and owner and not state.get("review_required")
    ):
        state["parent_delivery"] = True
        scope_fields.append("kontor/parent-delivery@1")
    # Only new watched ordinary assignments may offer their settled seat.
    # Bind placement and delegation independently of the next goal's prompt.
    if "seat_scope" in state or (
        not state["revision"] and watch and not owner and not state.get("review_required")
    ):
        def seat_scope(digest):
            return guidance._hash([
                project, binding, role, owner, digest, modes,
                {k: v for k, v in place.items() if k not in ("expires_at", "commit")},
            ])

        identity = seat_scope(host_hash)
        require(state.setdefault("seat_scope", identity) == identity, "Seat scope changed.")
        scope_fields.append(["kontor/settled-seat@1", identity])
        if not state["revision"] or "seat_placement" in state:
            locator = seat_scope(None)
            require(state.setdefault("seat_placement", locator) == locator, "Seat placement changed.")
            scope_fields.append(["kontor/seat-placement@1", locator])
    if legacy:
        require("seat_placement" in state, "Host reconciliation needs supervised seat reuse.")
        scope_fields.append(["previous_host_file", legacy])
    # An older reader must not act on a fresh reservation without the lease.
    # Keep existing scope digests intact for retries and passive reconciliation.
    if not state["revision"] or state.get("owner_required") is True:
        scope_fields.append("kontor/assignment-owner@1")
        state["owner_required"] = True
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
    legacy_refusals = not state.get("route_hold_required")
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
        scope = state["scope"] = guidance._hash([*scope_fields, "route_hold_v1"])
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
        task=place["task"],
        role=role,
        orchestration="paseo-direct",
        operation=goal,
        fleet=policy_hash,
    )
    if "epic" in place:
        labels["epic"] = place["epic"]

    def retain(proof, *, checkpoint=None):
        nonlocal checkpoint_watch
        # A watch remains enrolled until independent settlement. Seal only
        # metadata under the same lease, original grant and exact reservation.
        if observe or "reply_proof" in state or not (state.get("recovery") or {}).get("watch"):
            return
        require(
            watch
            and state["recovery"]["watch"] == guidance._hash(watch)
            and (orphan is not None or eligible()),
            "Watch authorization changed.",
        )
        check_inputs()
        guard()
        if not (state.get("review_binding") and "terminal_commit_sha256" in proof):
            _deadline({"expires_at": attempts[-1]["send_expiry"]})
        if checkpoint is None and state.get("parent_delivery"):
            # Keep an ordinary lead job watched until its result is recorded.
            return
        with guidance._history(project, wait=False) as db:
            _check_pending(db, goal, slot, state)
            _check_watch(db, goal, watch)
            sealed = dict(state, revision=state["revision"] + 1)
            if checkpoint is None:
                sealed["reply_proof"] = proof
            else:
                require(state["phase"] == "accepted", "Missing checkpoint input.")
                sealed["checkpoint_proof"] = checkpoint
            if state["phase"] == "sending":
                # The original send acknowledgement and terminal observation
                # were both lost. Save them in one guarded ledger transaction.
                require(
                    not state["recovery"]["attempts"]
                    and "accepted_id" not in attempts[-1]
                    and "terminal_commit_sha256" in proof,
                    "Inconsistent original input.",
                )
                sealed.update(
                    phase="accepted",
                    attempts=[*attempts[:-1], dict(attempts[-1], accepted_id=proof["input_id"])],
                )
            db.execute(
                "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
                (sealed["revision"], json.dumps(sealed, sort_keys=True), goal),
            )
        state.update(sealed)
        if checkpoint is not None:
            checkpoint_watch = True

    def managed(attempt):
        return (
            supervise and not observe and "reuse" not in attempt
            and attempt["provider"] in _POOL_PROVIDERS
            and binding in settings.get("zerosub_exhaustion_bindings", [])
            and state.get("switch_intent") == guidance._hash(settings)
        )

    def settle_probe(attempt, info, rows):
        bound = time.monotonic() + _SWITCH_READBACK_SECONDS
        while supervise and not observe:
            if info.get("Status") == "running":
                if not _wait_turn(info, place, attempt):
                    break
            elif (managed(attempt) and len(rows) == 2 and rows[0].get("text") == check
                  and continuation.quota_notice(attempt["provider"], info["Status"], rows[1])
                  and time.monotonic() < bound and _remaining(place, attempt) > 0):
                # ZeroSub may be settling its own account switch. This is
                # bounded readback of the original seat, never a new input.
                time.sleep(0.5)
            else:
                break
            if initiator is not None:
                authorize()
            info, rows = _inspect(place, attempt, labels, title, owner)
        status = (_reuse_ready(info, rows, attempt) if "reuse" in attempt
                  else _probe(info, rows, check, attempt.get("provider")))
        return info, rows, status

    def check_refusal(attempt, rows):
        if len(rows) == 3:
            require(managed(attempt), "No original ZeroSub switch binding.")
            return "pool"
        # _probe already requires the exact work-free readiness exchange.
        # An unsupported provider or model is independent of quota. Keep
        # that distinction across retries and all later route decisions.
        error = rows[1]["text"].strip().casefold()
        if error.startswith("[system error] provider unavailable"):
            return "provider"
        if error.startswith("[system error] model retired"):
            return "model"
        # A bare alias can represent a whole managed family, even when
        # only one account name is mapped in the project's fleet.
        require(
            not _pooled(attempt, definition)
            and not (
                attempt["provider"] in _POOL_PROVIDERS
                and binding in settings.get("zerosub_exhaustion_bindings", [])
            ),
            "Account pool exhaustion unproven.",
        )

    def route_fields(route):
        doc = direct._mapping(direct.load_settings(host_data))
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

    def check_release(route):
        # A project handoff may provide a fast final source check. Reuse it
        # after slow native reads, including both continuation release checks.
        confirm_selection = check_handoff(path, host, route)
        confirm_hold = check_hold(route)
        if confirm_selection is None:
            return confirm_hold

        def confirm():
            confirm_hold()
            confirm_selection()

        return confirm

    def balance(route):
        if (
            not callable(latest_capacity)
            or not callable(route_held)
            or route["provider"] in _POOL_PROVIDERS
        ):
            return None
        identity = route_fields(route)
        value = latest_capacity(config_dir=path, **identity)
        if value is None:
            return None
        root = direct._mapping(direct.load_settings(entry))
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

    def optional_balance(route):
        # An invalid collector reading cannot reopen its route, but it must
        # not prevent an independently eligible provider from being used.
        try:
            return balance(route)
        except (OSError, ValueError, TypeError, KeyError, RuntimeError):
            return None

    def refusal_session(attempt, rows):
        # The CLI view alone cannot establish that the native queue is empty.
        return guidance._hash(
            continuation.session(place, attempt, "error", rows[1], rows[0]["messageId"])
        )

    def refuse(attempt, info, rows):
        cause = check_refusal(attempt, rows)
        if cause == "pool":
            attempt["pool_proof"] = continuation.readiness_pool(
                place, dict(attempt, agent_id=info["Id"]), info["Status"], rows, None
            )
        elif cause:
            attempt["unsupported"] = cause
        attempt.update(
            agent_id=info["Id"],
            refusal_id=rows[0]["messageId"],
            refusal_hash=guidance._hash(rows),
        )
        if "capacity_pin" in attempt and re.match(
            r"^\[System Error\] Insufficient Balance(?: |$)", rows[1]["text"].strip(), re.I
        ):
            try:
                # A stale baseline grants no future retry. Placement itself
                # is covered independently by the current hold checks.
                _check_freshness(attempt["capacity_pin"])
                session = refusal_session(attempt, rows)
            except (OSError, ValueError, TypeError, KeyError):
                pass  # No baseline for reentry. Keep the original exclusion.
            else:
                attempt.update(
                    refused_at=datetime.now(timezone.utc).isoformat(), refusal_session=session
                )
        # An old placement can itself refuse. Verify all refusals together
        # before the save binds the hold marker and ends legacy recovery.
        pin_legacy(attempts)
        _save(project, goal, state, "capacity")

    def pin_legacy(prior, ready=None, reused=None):
        refusals = [old for old in prior if old.get("refusal_id")]
        if legacy_refusals and any("refusal_hash" not in old for old in refusals):
            reconcile(
                prior, ready, reused, upgrade=True,
                retained=bool(attempts and "correction" in attempts[-1]),
                allow_correction=bool(attempts and "correction" in attempts[-1]),
                project=project,
            )

    def reconcile(
        prior, ready, reused, *, upgrade=False, destination=None,
        retained=False, allow_correction=False, project=None,
        check_checkout=True,
    ):
        """A late effect on any refused seat cancels the entire new proposal."""
        ids = {a["agent_id"] for a in prior}
        seats = _native(goal)
        expected = ids | ({ready} if ready and not (reused or retained) else set())
        require(
            len(ids) == len(prior)
            and (not ready or ready not in ids)
            and len(expected) == len(seats)
            and {s.get("id") for s in seats} == expected,
            "Existing operation needs reconciliation.",
        )
        for old in prior:
            if not old.get("refusal_id"):
                # A stopped start has its own settled-seat evidence and never
                # carries a capacity refusal to reconcile here.
                continue
            tags = dict(labels, attempt=old["nonce"], guidance=old["level"])
            seat, events = _inspect(place, old, tags, title, owner)
            require(
                "ready_id" not in old
                and "accepted_id" not in old
                and "send_expiry" not in old
                and _probe(seat, events, check, old.get("provider")) == "capacity"
                and check_refusal(old, events) == (
                    "pool" if "pool_proof" in old else old.get("unsupported")
                )
                and ("pool_proof" not in old or old["pool_proof"] == continuation.readiness_pool(
                    place, old, seat["Status"], events, destination
                ))
                and old.get("refusal_id") == events[0]["messageId"]
                and (
                    old.get("refusal_hash") == guidance._hash(events)
                    or (upgrade and "refusal_hash" not in old and not {
                        "capacity_pin", "restored", "unsupported", "refused_at", "refusal_session"
                    }.intersection(old))
                )
                and (
                    "refused_at" not in old
                    or old.get("refusal_session") == refusal_session(old, events)
                ),
                "Prior refusal changed or cannot be verified.",
            )
            if upgrade:
                # Persist with the next guarded reservation, before its effect.
                # No reconstructed capacity pin or retroactive retry authority.
                old.setdefault("refusal_hash", guidance._hash(events))
        if check_checkout:
            _checkout(place)
        _vacant(
            place, role, ids, ready=ready,
            allow_correction=allow_correction, project=project,
        )

    def before_effect(route, current, prior, ready=None, enrolled=None):
        # Run slow project callbacks before the final native and ownership
        # reads. They may yield while the session or reservation changes.
        proof = None
        confirm_hold = check_release(route)
        if current.get("restored"):
            proof = balance(route)
            # A generation change before placement cancels that proposal.
            # Only the existing verified ready seat can keep its reservation.
            sufficient = _reserved_capacity if ready else _same_capacity
            require(
                sufficient(current["capacity_pin"], proof),
                "Capacity evidence changed.",
            )
        if ready:
            guard()
            if enrolled and not require_watch:
                require(eligible(), "Watch authorization changed.")
        reused = current.get("reuse")
        if any("pool_proof" in item for item in prior):
            require(
                route["provider"] in _POOL_PROVIDERS or (
                    route["provider"] == "opencode" and settings.get("recovery_scope") == "fleet"
                ),
                "No eligible ZeroSub successor.",
            )
        reconcile(
            prior, ready, reused, destination=route["provider"],
            retained="correction" in current,
            allow_correction="correction" in current,
            project=project, check_checkout=False,
        )
        if reused:
            _same_checkout(place, reused)
        if ready:
            seat, events = _inspect(place, current, labels, title, owner)
            require(
                seat["placement_unchanged"]
                and (_reuse_ready(seat, events, current) if reused
                     else _probe(seat, events, check, current.get("provider"))) == "ready"
                and events[0]["messageId"] == current["ready_id"]
                and guidance._hash(events) == readiness["history"],
                "Readiness or placement changed before work input.",
            )
        if ready and review_target is not None:
            _, token = notice.target(review_target, project, goal, state, binding)
            require(token == state["review_notify"], "Notification grant changed before send.")
        guard()
        if enrolled and not require_watch:
            require(eligible(), "Watch authorization changed.")
        check_inputs()
        with guidance._history(project, wait=False) as db:
            if enrolled:
                _check_watch(db, goal, watch)
            _check_pending(db, goal, slot, state)
        if initiator is not None:
            _release_guarded(project, goal, state, authorize)
        # Ownership and ledger checks can overlap a source edit or route hold.
        # Leave only the clock checks after the final veto.
        confirm_hold()
        if proof is not None:
            _check_freshness(proof)
        require(
            all(item["pool_proof"]["reset"] > time.time() * 1000
                for item in prior if "pool_proof" in item),
            "Account pool decision expired.",
        )
        _deadline(place)

    def denied_accounts():
        rejected = dict.fromkeys(a["account"] for a in attempts if a.get("refusal_id"))
        aliases = {a["provider"] for a in attempts if a.get("unsupported") == "provider"}
        families = {a["provider"] for a in attempts if "pool_proof" in a}
        aliases.update(families)
        if aliases:
            host_doc = direct._mapping(direct.load_settings(host_data))
            for key, value in direct._mapping(host_doc["provider_accounts"]).items():
                account = direct._mapping(value)
                if account.get("native_alias") in aliases or account.get("provider") in families:
                    rejected[key] = None
        return tuple(rejected), aliases

    def renew(reason, message, skip_providers=()):
        switching = reason in _SWITCH_REASONS
        active = _effective(state)
        rejected = set(failed)
        if attempts[-1].get("restored") and attempts[-1]["provider"] not in outages:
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
            host_doc = direct._mapping(direct.load_settings(host_data))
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
            elif reason == "capacity" and not (outage or retired):
                require(
                    not _pooled(active, definition)
                    and not (
                        recovery.get("zerosub")
                        and active["provider"] in _POOL_PROVIDERS
                    ),
                    "Account pool exhaustion unproven.",
                )
            destinations = _POOL_PROVIDERS
            if settings.get("recovery_scope") == "fleet" and "opencode" in modes:
                destinations = destinations | {"opencode"}
            for key, value in accounts.items():
                account = direct._mapping(value)
                alias = account.get("native_alias")
                if alias in skip_providers or account.get("provider") in skip_providers:
                    rejected.add(key)
                elif alias == active["provider"]:
                    # An explicit transfer requests another provider. A usage
                    # failure cannot bypass a better-ranked eligible account.
                    if reason in ("handoff", "pool_exhausted") or outage:
                        rejected.add(key)
                elif alias not in destinations:
                    rejected.add(key)
        def select():
            proposal = direct.resolve_direct(
                path, host, binding, unavailable_accounts=tuple(sorted(rejected)),
                excluded_vendors=excluded, route_held=route_held,
            )
            if switching:
                selected = direct._mapping(proposal["receipt"]["body"].get("selected"))
                require(guidance._text(selected.get("vendor")) not in excluded,
                        "The proposed replacement is an excluded contributor.")
            return proposal

        route = select()
        if (switching and retired and route["provider"] == active["provider"]
                and route["model"] == active["model"]):
            # A native switch can only cross providers. A second account on
            # the same alias must not hide a usable alternative down the chain.
            same = {k for k, v in accounts.items()
                    if direct._mapping(v).get("native_alias") == active["provider"]}
            if route["account"] in same - rejected:
                rejected.update(same)
                route = select()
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
            confirm_hold = check_release(route)
            check_inputs()
            return confirm_hold

        def refresh_route():
            # Choose the route again after slow checks, never transfer the pin.
            latest = select()
            require(
                all(
                    latest[k] == route[k]
                    for k in (
                        "account",
                        "provider",
                        "model",
                        "effort",
                        "policy_hash",
                        "host_hash",
                    )
                ),
                "Placement changed before delivery.",
            )
            check_handoff(path, host, latest)
            check_inputs()
            return latest

        target = None
        if switching:
            mode = modes.get(route["provider"])
            require(
                route["provider"] in destinations
                and route["provider"] != active["provider"]
                and mode in {"auto", "auto-review", "build", "default"},
                "No eligible alternative provider.",
            )
            target = {k: route[k] for k in ("account", "provider", "model", "effort")}
            target["mode"] = mode
        return check_route, target, route, refresh_route

    def correction_allowed():
        return bool(
            owner
            and watch
            and bind_review is None
            and not state.get("review_required")
            and not state.get("review_binding")
            and state.get("watch_intent") == guidance._hash(watch)
            and eligible()
        )

    def correction_ready(attempt_value, route_value, closed=False):
        release_error = None

        def ready_release():
            nonlocal release_error
            try:
                check_handoff(path, host, route_value)
                guard()
                check_inputs()
                _deadline(place)
                _checkout(place)
                candidate = _vacant(
                    place,
                    role,
                    {a["agent_id"] for a in attempts if a is not attempt_value},
                    allow_correction=True,
                    project=project,
                )
                require(
                    candidate is not None
                    and candidate.get("id") == attempt_value["agent_id"],
                    "The worker changed. Run the command again.",
                )
                if bundle_role:
                    check_handoff(path, host, route_value)
                    guard()
                    check_inputs()
                    _deadline(place)
            except Exception as error:
                release_error = error
                raise

        try:
            result = _send_ready(place, attempt_value, check, owner, ready_release)
        except (ValueError, OSError):
            raise DispatchError(
                "The readiness message is not confirmed; the order was not sent. "
                "Run the command again. If you see this message twice, archive "
                "the worker if it is yours and run the command again. A fresh "
                "worker starts then."
            ) from None
        if result == {"unusable": True}:
            if closed and not correction_retry:
                return True
            raise DispatchError(_WORKER_FRESH)
        if result == {"withheld": True}:
            if release_error is not None:
                raise release_error
            raise DispatchError(
                "The worker changed just before the message; nothing was sent. "
                "Run the command again."
            )
        try:
            _paseo("wait", attempt_value["agent_id"], "--timeout", "12")
        except direct.DirectRouteError:
            pass
        return False

    correction_worker = None
    correction_retry = False
    skip_correction = False
    restarted = False

    def start_again(attempt, info, rows):
        nonlocal restarted
        require(
            "reuse" not in attempt and "correction" not in attempt,
            "The connection failed before any work was sent. Run the same command again.",
        )
        attempt.update(agent_id=info["Id"])
        _save(project, goal, state, "placing")
        time.sleep(continuation.QUIET / 1000)
        latest, events = _inspect(place, attempt, labels, title, owner)
        require(
            latest.get("Status") == "error" and events == rows,
            "Placement is not settled.",
        )
        attempt["stopped_id"] = rows[0]["messageId"]
        _save(project, goal, state, "capacity")
        if restarted:
            raise DispatchError(
                "The connection failed before any work was sent. Run the same command again."
            )
        restarted = True

    while True:
        failed, outages = denied_accounts()
        placing = state.get("phase") in (None, "capacity")
        if (
            not observe
            and state.get("phase") == "placing"
            and attempts
            and "correction" in attempts[-1]
        ):
            if not correction_allowed():
                raise DispatchError(
                    "The watcher authorization changed. Record this job as failed "
                    "and dispatch a new goal."
                )
            correction_worker = attempts[-1].get("agent_id")
            correction_retry = True
            attempts.clear()
            state["phase"] = None
            placing = True
        allow_correction = False
        if observe and state.get("phase") == "capacity":
            return _correction_receipt({**state, "status": "capacity"})
        if placing:
            require(not observe, "No pending effect to observe.")
            _fresh_listing()
            _deadline(place)
            require(
                {s.get("id") for s in _native(goal)} == {a["agent_id"] for a in attempts},
                "Existing operation needs reconciliation.",
            )
            if bundle_role:
                _workspace(place)
            else:
                _checkout(place)
            allow_correction = bool(
                not attempts and correction_allowed() and not skip_correction
            )
            seat = _vacant(
                place, role, {a["agent_id"] for a in attempts},
                lookup=(lambda seats: _last_seat(project, state, labels, seats))
                if not attempts and "seat_scope" in state else None,
                allow_reuse=bool(
                    not attempts and not owner and "seat_scope" in state and watch
                    and state.get("watch_intent") == guidance._hash(watch) and eligible()
                ),
                allow_correction=allow_correction,
                project=project,
            )
            if correction_worker and (
                seat is None or seat.get("id") != correction_worker
            ):
                listed = _rows("ls", "-a", "-g", "--background")
                matches = [row for row in listed if row.get("id") == correction_worker]
                require(
                    len(matches) == 1 and bool(matches[0].get("archivedAt")),
                    "Paseo does not show this worker as archived, so no second worker "
                    "starts. Run the command again. If the worker was deleted, record "
                    "this job as failed and dispatch a new goal.",
                )
                seat = None
            correction_worker = None
        else:
            attempt = _effective(state)
            labels.update(attempt=attempt["nonce"], guidance=attempt["level"])
            info, rows = _inspect(place, attempt, labels, title, owner)
            if sealed_review is not None:
                require(
                    state["phase"] == "accepted"
                    and sealed_review == state.get("reply_proof")
                    and info["placement_unchanged"]
                    and info.get("Status") in ("idle", "closed")
                    and not state["recovery"]["attempts"],
                    "Original review changed.",
                )
                if info["Status"] == "closed":
                    observed = _closed_reply(
                        project,
                        fields,
                        place,
                        state,
                        labels,
                        check,
                        info,
                        rows,
                        sealed=True,
                        read_result=read_review_result,
                    )
                else:
                    observed = reply.proof(
                        state,
                        attempt,
                        place,
                        title,
                        labels,
                        None,
                        review_probe=check,
                        read_result=read_review_result,
                    )
                require(observed == sealed_review, "Recorded review changed.")
                return dict(status="review_rechecked", reply_proof=observed)
            if state["phase"] in ("sending", "accepted", "checking", "resuming"):
                return _correction_receipt(
                    _supervise(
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
                        retain,
                        single=orphan is not None,
                        scan_until=scan_until,
                        owner=owner,
                        observe=observe,
                        authorize=guard,
                        terminal=terminal,
                        parent_watched=watched_by_parent(),
                        side_work=side_work,
                    )
                )
            _fresh_listing()
            info, rows, status = settle_probe(attempt, info, rows)
            if observe:
                return _correction_receipt({**state, "status": status})
            if status == "capacity":
                refuse(attempt, info, rows)
                continue
            if status == "stopped":
                start_again(attempt, info, rows)
                continue
        _deadline(place)
        prior = attempts[:] if placing else attempts[:-1]
        pin_legacy(prior, None if placing else info["Id"],
                   None if placing else attempt.get("reuse"))
        reopened = {}
        for account, refusal in {a["account"]: a for a in prior}.items():
            if (account in unavailable or refusal["provider"] in outages
                    or not refusal.get("refused_at")):
                continue
            reserved = not placing and attempt.get("restored") and account == attempt["account"]
            fresh_pin = balance(refusal) if reserved else optional_balance(refusal)
            retained = reserved and _reserved_capacity(attempt["capacity_pin"], fresh_pin)
            if retained or _uplift(refusal, fresh_pin, prior):
                reopened[account] = (refusal["provider"], refusal["model"], fresh_pin)
        blocked = tuple(k for k in failed if k not in reopened)

        def veto(*, config_dir, account, provider, model_id):
            if any(old.get("unsupported") == "model" and old["model"] == model_id for old in prior):
                return True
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
                    and _reserved_capacity(attempts[-1]["capacity_pin"], proof),
                    "Capacity generation changed.",
                )
                attempts[-1]["capacity_pin"] = _own_pin(proof)
            pin.update(restored=True, capacity_pin=_own_pin(proof))
        if placing:
            attempt = dict(pin, nonce=os.urandom(16).hex())
            if state.get("parent_delivery"):
                attempt["parent_probe"] = True
            if "seat_placement" in state:
                state["seat_host"] = _seat_host(host_data, pin)
            if legacy:
                require(seat and not attempts, "Previous host evidence requires the settled seat.")
            if seat:
                if allow_correction:
                    try:
                        _settled(project, state, seat, pin, owner, goal)
                    except DispatchError as error:
                        if (
                            seat.get("status") == "closed"
                            and not correction_retry
                            and str(error) == _WORKER_FRESH
                        ):
                            seat = None
                        else:
                            raise
                    if seat is not None:
                        current = direct._mapping(_paseo("inspect", seat["id"]))
                        require(
                            current.get("Status") == seat.get("status"),
                            "The worker changed. Run the command again.",
                        )
                        require(
                            current.get("PendingPermissions") == [],
                            "This worker waits for an answer to a permission request. "
                            "Answer it and run the command again.",
                        )
                        if (
                            current.get("Id") == seat["id"]
                            and current.get("Archived") is False
                            and current.get("ParentAgentId") == owner
                            and current.get("Cwd") == place["cwd"]
                            and all(
                                current.get(key.title()) == attempt[key]
                                for key in ("provider", "model", "mode")
                            )
                            and current.get("Thinking") == attempt["effort"]
                            and isinstance(current.get("Name"), str)
                            and bool(current["Name"].strip())
                        ):
                            attempt.update(
                                correction=dict(
                                    labels=direct._mapping(seat.get("labels")),
                                    title=_sha(current["Name"]),
                                    message_id=str(uuid.uuid4()),
                                ),
                                agent_id=seat["id"],
                            )
                        elif seat.get("status") == "closed" and not correction_retry:
                            seat = None
                        else:
                            raise DispatchError(_WORKER_FRESH)
                else:
                    reuse = _reuse(project, state, seat, pin, legacy, seat_scope)
                    attempt.update(reuse=reuse, agent_id=reuse["agent_id"])
                    current, events = _inspect(place, attempt, labels, title, owner)
                    _reuse_ready(current, events, attempt)
                    _same_checkout(place, reuse)
                    require(
                        continuation.session(
                            place, attempt, "idle", events[-1], events[0]["messageId"]
                        )
                        == (reuse["anchor"]["session_sha256"], reuse["anchor"]["through"]),
                        "Retained native session changed.",
                    )
            if "capacity_pin" not in attempt:
                baseline = optional_balance(route)
                if baseline:
                    attempt["capacity_pin"] = _own_pin(baseline)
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
            if bundle_role and "reuse" not in attempt:
                _check_verified_qa(place)
            check_handoff(path, host, route)
            if bundle_role and "reuse" not in attempt:
                # The handoff read can outlive an instruction or checkout change.
                _require_clean_checkout(place)
            if require_watch:
                guard()
            if bundle_role and watch and not require_watch:
                require(
                    eligible() and state.get("watch_intent") == guidance._hash(watch),
                    "Watch authorization changed.",
                )
            check_inputs()
            _deadline(place)
            attempt["placement_expiry"] = place["expires_at"]
            if "seat_scope" in state:
                state["seat_labels"] = guidance._hash(attempt.get("reuse", {}).get("labels", labels))
                state["seat_title"] = attempt.get("reuse", {}).get("title", _sha(title))
            _save(project, goal, state, "placing")
            try:
                if "reuse" not in attempt:
                    before_effect(route, attempt, prior)
            except Exception:
                # This proposal demonstrably never reached the native client.
                # A process loss or any later failure leaves the reservation intact.
                attempts.pop()
                _save(project, goal, state, "capacity")
                raise
            if initiator is not None:
                with guidance._history(project, wait=False) as db:
                    _check_pending(db, goal, slot, state)
                _release_guarded(project, goal, state, authorize)
            if initiator is not None or bundle_role:
                _deadline(place)
                route_window = route["receipt"]["body"]["selected_validity"]
                _deadline(
                    {"expires_at": route_window["valid_until"]},
                    _CHECKS_EXPIRED if bundle_role else "Placement window expired.",
                )
            if "reuse" not in attempt:
                if "correction" in attempt:
                    if correction_ready(
                        attempt, route, closed=seat.get("status") == "closed"
                    ):
                        attempts.clear()
                        state["phase"] = None
                        skip_correction = True
                        continue
                else:
                    _start(path, place, attempt, labels, title, check)
        info, rows = _inspect(place, attempt, labels, title, owner)
        info, rows, outcome = settle_probe(attempt, info, rows)
        attempt["agent_id"] = info["Id"]
        if outcome == "stopped":
            start_again(attempt, info, rows)
            continue
        if outcome == "capacity":
            if "correction" in attempt:
                raise DispatchError(_WORKER_LIMIT)
            refuse(attempt, info, rows)
            continue
        _checkout(place)
        _vacant(
            place,
            role,
            {a["agent_id"] for a in attempts[:-1]},
            ready=info["Id"],
            allow_correction="correction" in attempt,
            project=project,
        )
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
            _deadline(place)
        enrolled = (state.get("recovery") or {}).get("watch")
        if "reuse" in attempt:
            anchor = attempt["reuse"]["anchor"]
            require(
                enrolled and state["recovery"]["checkout"] == attempt["reuse"]["checkout"]
                and state["recovery"]["session"] == anchor["session_sha256"]
                and state["recovery"]["seq"] == anchor["through"],
                "New supervision must match the retained session.",
            )
        if bind_review is not None:
            require(enrolled and eligible(), "No current authority for a supervised review.")
            state.setdefault("review_input", str(uuid.uuid4()))
            review = reply.bind(bind_review, project, goal, scope, place, owner, attempt)
            require(
                state.setdefault("review_binding", review) == review,
                "Original review binding changed.",
            )
            if review_target is not None:
                _, token = notice.target(review_target, project, goal, state, binding)
                require(
                    state.setdefault("review_notify", token) == token and token != watch["grant"],
                    "Expected a distinct original notification grant.",
                )
        # A granted supervised placement cannot fall back to foreground
        # delivery if enrollment fails or a retry lacks the original grant.
        needs_watch = require_watch or "watch_intent" in state
        if not needs_watch or enrolled:
            _save(project, goal, state, "sending", watch=watch if enrolled else None)
        issued = False
        sent = False
        lead_subscribed = None
        release_error = None

        def release():
            nonlocal issued, lead_subscribed
            require(not needs_watch or enrolled, _ENROLLMENT_FAILED)
            guard()
            if enrolled and not require_watch:
                require(eligible(), "Watch authorization changed.")
            slow_started = time.monotonic()
            if bundle_role:
                _workspace(place)
                _check_verified_qa(place)
            else:
                _checkout(place)
            if "reuse" in attempt:
                _same_checkout(place, attempt["reuse"])
            expected = {a["agent_id"] for a in attempts}
            seats = _native(goal)
            retained = "reuse" in attempt or "correction" in attempt
            require(
                len(expected) == len(attempts)
                and len(seats) == len(attempts) - int(retained)
                and {s.get("id") for s in seats}
                == (expected - {info["Id"]} if retained else expected),
                "Ambiguous placement.",
            )
            # Slow placement checks run before the final route and observer reads,
            # so any drift they cause is observed again below.
            _vacant(
                place,
                role,
                expected - {info["Id"]},
                ready=info["Id"],
                allow_correction="correction" in attempt,
                project=project,
            )
            confirm_hold = check_release(route)
            proof = None
            if attempt.get("restored"):
                proof = balance(route)
                require(
                    _reserved_capacity(attempt["capacity_pin"], proof),
                    "Capacity evidence changed.",
                )
            if any("pool_proof" in item for item in prior):
                require(
                    route["provider"] in _POOL_PROVIDERS or (
                        route["provider"] == "opencode"
                        and settings.get("recovery_scope") == "fleet"
                    ),
                    "No eligible ZeroSub successor.",
                )
            reconcile(
                prior, info["Id"], attempt.get("reuse"),
                destination=route["provider"],
                retained="correction" in attempt,
                allow_correction="correction" in attempt,
                project=project, check_checkout=False,
            )
            latest, events = _inspect(place, attempt, labels, title, owner)
            require(
                latest["placement_unchanged"]
                and (_reuse_ready(latest, events, attempt) if "reuse" in attempt
                     else _probe(latest, events, check, attempt.get("provider"))) == "ready"
                and events[0]["messageId"] == readiness["ready_id"]
                and guidance._hash(events) == readiness["history"],
                "Readiness or placement changed before work input.",
            )
            # Catch a route-hold or source change from the final inspection
            # before selecting the route again. The repeat selection is the
            # last catalog read before authorization and effect.
            confirm_hold()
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
            if bundle_role:
                # Recheck after native readiness and route reads, before final authorization.
                _require_clean_checkout(place)
            if enrolled:
                guard()
                if not require_watch:
                    require(eligible(), "Watch authorization changed.")
            if review_target is not None:
                _, token = notice.target(review_target, project, goal, state, binding)
                require(token == state["review_notify"], "Notification grant changed before send.")
            if owner and lead_subscribed is None:
                try:
                    lead_subscribed = follow.subscribe(owner, info["Id"]) is True
                except Exception:
                    lead_subscribed = False
            check_inputs()
            with guidance._history(project, wait=False) as db:
                if enrolled:
                    _check_watch(db, goal, watch)
                _check_pending(db, goal, slot, state)
            if initiator is not None:
                _release_guarded(project, goal, state, authorize)
            confirm_hold()
            if proof is not None:
                _check_freshness(proof)
            require(
                all(item["pool_proof"]["reset"] > time.time() * 1000
                    for item in prior if "pool_proof" in item),
                "Account pool decision expired.",
            )
            _deadline(
                {"expires_at": fresh["receipt"]["body"]["selected_validity"]["valid_until"]},
                _CHECKS_EXPIRED,
            )
            _deadline(place)
            require(
                time.monotonic() - slow_started <= _SLOW_READS_LIMIT,
                _SLOW_CHECKS_EXPIRED,
            )
            issued = True

        def checked_release():
            nonlocal release_error
            try:
                release()
            except Exception as error:
                release_error = error
                raise

        def refusal(error):
            hidden = (
                route.get("account"),
                attempt.get("account"),
                info.get("Id"),
                attempt.get("agent_id"),
                place.get("project_id"),
                place.get("workspace_id"),
                place.get("cwd"),
                str(path),
                str(host),
            )
            return _seat_reason(error, hidden)

        try:
            try:
                if bind_review is not None or "parent_input" in attempt:
                    if "parent_input" in attempt:
                        require(enrolled, _ENROLLMENT_FAILED)
                        require(owner and watch and bind_review is None,
                                "Parent work requires the original watch.")
                    result = reply.send(
                        state,
                        attempt,
                        place,
                        info["Name"] if "correction" in attempt else title,
                        rows[-1],
                        guide["prompt"],
                        checked_release,
                    )
                    # Only the native pre-call refusal can undo a release.
                    # Lost replies and process exits remain reserved.
                    if result == {"withheld": True}:
                        issued = False
                        reason = refusal(release_error) if release_error else ""
                        raise DispatchError(
                            "Seat no longer ready." + (" " + reason if reason else "")
                        )
                    sent = True
                    if bind_review is not None and "send_response_sha256" in result:
                        state["review_send_sha256"] = guidance._sha(result["send_response_sha256"])
                        _save(project, goal, state, "sending")
                elif "reuse" in attempt:
                    result = _send_reused(
                        place, attempt, info["Name"], guide["prompt"], checked_release
                    )
                    if result == {"withheld": True}:
                        # The native gate positively ruled out the call. Keep
                        # this reservation and message ID for renewed preflight.
                        issued = False
                        reason = refusal(release_error) if release_error else ""
                        raise DispatchError(
                            "Retained seat changed before release."
                            + (" " + reason if reason else "")
                        )
                    sent = True
                else:
                    _send(info["Id"], guide["prompt"], checked_release)
                    sent = True
            except direct.DirectRouteError:
                if not issued:
                    raise
                # The send may already have reached this agent.
        except Exception:
            if issued:
                raise
            # No transport call has been made. Keep this exact ready seat.
            state.pop("recovery", None)
            attempt.pop("send_expiry")
            attempt.pop("ready_id")
            attempt["unissued"] = readiness
            _save(project, goal, state, "placing", watch=watch if enrolled else None)
            raise
        info, rows = _inspect(place, attempt, labels, title, owner)
        by_parent = watched_by_parent()
        receipt = _supervise(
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
            retain,
            owner=owner,
            authorize=guard,
            parent_watched=by_parent,
            side_work=side_work,
        )
        if (
            by_parent
            and sent
            and receipt.get("status") == "uncertain"
            and receipt.get("phase") == "sending"
        ):
            deadline = time.monotonic() + _SEND_READBACK_SECONDS
            for _ in range(int(_SEND_READBACK_SECONDS / _SEND_READBACK_INTERVAL)):
                left = deadline - time.monotonic()
                if left <= 0:
                    break
                time.sleep(min(_SEND_READBACK_INTERVAL, left))
                try:
                    info, rows = _inspect(place, attempt, labels, title, owner)
                    seen = _observe(
                        deepcopy(state), info, rows, check, place, title, lambda: None
                    )
                except (OSError, ValueError, TypeError, KeyError, AttributeError):
                    continue
                if seen.get("status") != "uncertain":
                    receipt = _supervise(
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
                        retain,
                        owner=owner,
                        authorize=guard,
                        parent_watched=by_parent,
                        side_work=side_work,
                    )
                    break
            if receipt.get("status") == "uncertain":
                receipt["note"] = _SEND_READBACK_NOTE
        if owner:
            if "note" not in receipt:
                receipt["note"] = _LEAD_RESTART_NOTE
            return {**receipt, "lead_subscribed": lead_subscribed is True}
        return _correction_receipt(receipt)

"""Pin direct guidance and collect independent verdicts without retaining prompts.

The coordinator supplies a fresh direct route and a trusted verifier's receipt.
This local history is advisory only. It grants no permission or delivery credit.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
import stat
import uuid
from collections.abc import Iterator
from contextlib import closing, contextmanager, suppress
from pathlib import Path

from . import direct

_ASSIGNMENT = {"goal_id", "role", "operation", "risk", "brief"}
_RESULT = {"assignment_id", "outcome", "executor", "verifier", "evidence_path"}
_REASSESSMENT = _RESULT | {"original_evidence_path", "original_evidence_hash"}
_OUTCOMES = {"verified", "failed", "intervention", "inconclusive"}
_LEVELS = {"minimal", "guided", "structured"}
_DEFAULTS = {"minimum": "minimal", "revision": "1", "verified_streak": 2}
_MAX_EVIDENCE_BYTES = 1024 * 1024
_LEAD_CORRECTION_NOTE = (
    "For an authorized correction use `fleet dispatch` with a new goal ID, "
    "the explicit correction object and the original worker. Keep the original limits. "
    "Use chat only for a hint while the job is open."
)


class GuidanceError(ValueError):
    """An assignment or its independent result could not be verified."""


class LedgerError(GuidanceError):
    """A local record could not be read or committed."""


_BUSY_ORDER = (
    "The local record is busy. Order status is unknown. Do not resend. "
    "Check the original order with --observe."
)


@contextmanager
def _read_ledger(path: Path) -> Iterator[sqlite3.Connection]:
    """Wait briefly on passive reads only. Keep immediate pre-send fences strict."""
    try:
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=2)) as db:
            yield db
    except sqlite3.Error as error:
        if (getattr(error, "sqlite_errorcode", 0) & 255) in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
            raise LedgerError(_BUSY_ORDER) from None
        raise


def _hash(value: object) -> str:
    try:
        data = json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)
    except (TypeError, ValueError, RecursionError):
        raise GuidanceError("Guidance fields must be JSON values.") from None
    return hashlib.sha256(data.encode()).hexdigest()


def _sha(value: object) -> str:
    if not isinstance(value, str) or not re.fullmatch("[0-9a-f]{64}", value):
        raise GuidanceError("Expected a SHA-256 digest.")
    return value


def _text(value: object) -> str:
    if not isinstance(value, str) or not value.strip():
        raise GuidanceError("Expected a nonempty text field.")
    return value


def _config(config_dir: Path, *, include_settings: bool = False) -> tuple[str, dict]:
    try:
        try:
            root = config_dir.resolve(strict=True)
        except OSError as error:
            raise direct._error_with_path(error, config_dir)
        path = direct._reference(root, "orchestration/orchestration.yml")
        try:
            raw = path.read_bytes()
        except OSError as error:
            raise direct._error_with_path(error, path)
        data = direct.load_entry(raw)
        project = direct._mapping(data.get("project"))
        roots = direct._mapping(project.get("resource_roots"))
        if data.get("schema_version") != 1 or not roots:
            raise GuidanceError("Missing project identity.")
        identity = _hash(
            {
                "key": _text(project.get("key")),
                "resource_roots": {_text(k): _text(v) for k, v in roots.items()},
            }
        )
        settings = {}
        if include_settings:
            tooling_path = root / "orchestration/tooling.yml"
            try:
                tooling_path.lstat()
            except FileNotFoundError:
                return identity, settings
            except OSError as error:
                raise direct._error_with_path(error, tooling_path)
            path = direct._reference(root, "orchestration/tooling.yml")
            try:
                raw = path.read_bytes()
            except OSError as error:
                raise direct._error_with_path(error, path)
            tooling = direct._mapping(direct.load_settings(raw))
            # Keep existing empty-settings pins. Never hide a type error such
            # as 2.0 in place of 2 from the native evaluator.
            settings = dict(direct._mapping(tooling.get("guidance", {})))
            for key, default in _DEFAULTS.items():
                if type(settings.get(key)) is type(default) and settings[key] == default:
                    del settings[key]
        return identity, settings
    except FileNotFoundError:
        raise GuidanceError("Cannot verify the selected guidance configuration.") from None
    except (TypeError, ValueError, direct.yaml.YAMLError):
        raise GuidanceError("Cannot verify the selected guidance configuration.") from None


def _read_bytes(path: Path, limit: int, *, private=False) -> bytes:
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as source:
            info = os.fstat(fd)
            if private and (info.st_uid != os.getuid() or info.st_mode & 0o077 or info.st_nlink != 1):
                raise GuidanceError("Expected private recovery evidence.")
            if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
                raise GuidanceError("Expected a bounded regular file.")
            raw = source.read(limit + 1)
            if len(raw) != info.st_size:
                raise GuidanceError("The file changed while reading.")
        return raw
    except OSError:
        raise GuidanceError("Expected a readable regular file.") from None


def _json(path: Path, limit: int = 128 * 1024, *, private=False, recovery=False) -> tuple[dict, str]:
    try:
        raw = _read_bytes(path, limit, private=private)
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=direct._unique)
        if recovery and len(raw) > 128 * 1024 and not _recovery_request(direct._mapping(value)):
            raise GuidanceError("Expected a bounded result file.")
        return direct._mapping(value), hashlib.sha256(raw).hexdigest()
    except GuidanceError:
        raise
    except (OSError, ValueError, RecursionError):
        raise GuidanceError("Expected a regular file containing one JSON object.") from None


def _fields(path: Path, expected: set[str], *variants: set[str]) -> dict[str, str]:
    fields, _ = _json(path)
    if fields.keys() not in (expected, *variants):
        raise GuidanceError("Unexpected or missing guidance fields.")
    return {k: _text(v) for k, v in fields.items()}


def _state_file(project: str, *, create: bool = True) -> Path:
    base = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    if not base.is_absolute():
        raise GuidanceError("Expected an absolute state directory.")
    if not create:
        # Resolve the machine's state alias once, before inspecting private entries.
        base = base.resolve(strict=True)
    root = base / "kontor"
    if create:
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.is_symlink():
        raise GuidanceError("Cannot use a linked state directory.")
    folder = root / "guidance"
    if create:
        folder.mkdir(mode=0o700, exist_ok=True)
    info = folder.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise GuidanceError("Expected a private guidance directory.")
    path = folder / f"{project}.sqlite3"
    if create:
        try:
            os.close(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600))
        except FileExistsError:
            pass
    info = path.lstat()
    if (
        not stat.S_ISREG(info.st_mode)
        or info.st_nlink != 1
        or info.st_uid != os.getuid()
        or info.st_mode & 0o077
    ):
        raise GuidanceError("Expected a private guidance database.")
    return path


@contextmanager
def _history(project: str, *, wait: bool = True) -> Iterator[sqlite3.Connection]:
    try:
        with closing(sqlite3.connect(_state_file(project), timeout=30 if wait else 0)) as db, db:
            db.execute("BEGIN IMMEDIATE")
            db.execute("""CREATE TABLE IF NOT EXISTS pins (
                assignment_id TEXT PRIMARY KEY, scope TEXT, goal_id TEXT, brief_hash TEXT,
                cutoff INTEGER, profile TEXT, level TEXT, prompt_hash TEXT)""")
            db.execute("""CREATE TABLE IF NOT EXISTS results (
                sequence INTEGER PRIMARY KEY, assignment_id TEXT UNIQUE, outcome TEXT,
                evidence_hash TEXT UNIQUE, payload_hash TEXT UNIQUE, request_hash TEXT)""")
            # Never replace a settlement or change a pin. Legacy pins saw no
            # reassessments. A separate cutoff distinguishes two pins created
            # between the same pair of final results.
            db.execute("""CREATE TABLE IF NOT EXISTS reassessments (
                sequence INTEGER PRIMARY KEY, assignment_id TEXT UNIQUE NOT NULL,
                original_evidence_hash TEXT NOT NULL, evidence_hash TEXT UNIQUE NOT NULL,
                payload_hash TEXT UNIQUE NOT NULL, request_hash TEXT NOT NULL)""")
            db.execute("""CREATE TABLE IF NOT EXISTS pin_reassessments (
                assignment_id TEXT PRIMARY KEY, cutoff INTEGER NOT NULL)""")
            # Preserve the original work scope without storing the prompt, ticket
            # or worker labels. Old pins remain valid and are never rewritten.
            from . import legacy

            legacy.snapshot(db)
            db.execute("""CREATE TABLE IF NOT EXISTS pin_work (
                assignment_id TEXT PRIMARY KEY, prompt_hash TEXT NOT NULL,
                work_hash TEXT NOT NULL)""")
            yield db
    except (OSError, sqlite3.Error):
        raise LedgerError("Could not safely access the local guidance history.") from None


def _evaluate(request: dict) -> dict:
    reply = direct._mapping(direct._query(["kontor", "guidance", "--request", "stdin"], request))
    if reply.get("status") != 200:
        raise GuidanceError("Kontor refused the guidance request.")
    body = direct._mapping(reply.get("body"))
    _sha(body.get("profile"))
    _text(body.get("reason"))
    prompt = _text(body.get("prompt"))
    digest = hashlib.sha256(prompt.encode()).hexdigest()
    if (
        body.get("goal_id") != request["goal_id"]
        or _text(body.get("level")) not in _LEVELS
        or body.get("proposal_only") is not True
        or body.get("native_actuation_authorized") is not False
        or not prompt.startswith(request["brief"] + "\n\n")
        or body.get("prompt_hash") != digest
    ):
        raise GuidanceError("Kontor returned inconsistent guidance.")
    return body


def work_hash(role: str, ticket: str) -> str:
    family = "writer" if role in ("DEV", "SWE") else "role:" + role
    return _hash(["work-v1", family, ticket])


def _scope_version(db, scope):
    # Only this scope affects the guidance trial and the advice for a new goal.
    return db.execute("""SELECT count(*),max(r.sequence),max(a.sequence) FROM pins p
                         LEFT JOIN results r USING(assignment_id)
                         LEFT JOIN reassessments a USING(assignment_id)
                         WHERE p.scope=?""", (scope,)).fetchone()


def policy_content(config_dir, expected):
    """Compare parsed policy only when we can authenticate the original bytes."""
    try:
        entry = direct._reference(config_dir, "orchestration/orchestration.yml")
        selector = direct._mapping(direct.load_settings(entry.read_bytes()))
        ref = selector.get("fleet")
        if not ref or direct._mapping(selector.get("project")).get("fleet") != ref:
            return None
        data = direct._reference(config_dir, ref).read_bytes()
        if hashlib.sha256(data).hexdigest() == expected:
            policy = direct._mapping(direct.load_settings(data))
            direct.team_descriptions(policy)
            # Raw bytes stay pinned. Only the correction's executable policy comparison
            # ignores advisory text, just as it ignores comments and mapping order.
            policy.pop("team_descriptions", None)
            return _hash(policy)
    except (OSError, ValueError, TypeError, direct.yaml.YAMLError):
        return None
    return None


def _project_key(root: Path) -> str | None:
    path = direct._reference(root, "orchestration/orchestration.yml")
    selector = direct._mapping(direct.load_settings(path.read_bytes()))
    project = direct._mapping(selector.get("project"))
    tracker = direct._mapping(project.get("tracker", {}))
    key = _text(tracker.get("project_key", project.get("key")))
    return key if re.fullmatch(r"[A-Z][A-Z0-9_]*", key) else None


def _order_header(role: str, brief: str, *, project_key=None) -> list[str]:
    header = brief.splitlines()[0].split(" • ", 2)
    if (len(header) != 3 or header[0] != role or not header[2].strip()
            or (project_key is not None and header[1].partition("-")[0] != project_key)
            or not re.fullmatch(r"[A-Z][A-Z0-9_]*-[0-9]+", header[1])):
        return []
    return header


def _delivery_configured(root):
    try:
        (root / "orchestration/tooling.yml").lstat()
    except FileNotFoundError:
        return False
    path = direct._reference(root, "orchestration/tooling.yml")
    return "direct_delivery" in direct._mapping(direct.load_settings(path.read_bytes()))


def _configured_role(root, scope):
    roles = direct._mapping(direct._delivery(root).get("roles"))
    return roles.get(scope["binding_key"])


def _bound_role(root, scope):
    """Use the selected delivery policy, never a role inferred from a title."""
    if _configured_role(root, scope) != scope["role"]:
        raise GuidanceError("Assignment role does not match its configured binding.")


def _reader(root, scope, brief):
    if scope["role"] in ("DEV", "SWE"):
        return False
    _bound_role(root, scope)
    if brief.splitlines()[0].split(" • ", 1)[0] in ("DEV", "SWE"):
        raise GuidanceError("Original role contradicts a writer order.")
    return True


def _scope(config_dir, route, fields):
    project, settings = _config(config_dir, include_settings=True)
    scope = {
        "project": project,
        "settings": settings,
        **fields,
        "policy_hash": _sha(route.get("policy_hash")),
    }
    for key in ("provider", "model", "binding_key"):
        scope[key] = _text(route.get(key))
    effort = route.get("effort")
    scope["effort"] = None if effort is None else _text(effort)
    return scope


def retained_work(config_dir, assignment, routes):
    """Read an exact original order beside this assignment, never another workspace.

    The filename is only a locator. Verify the original project and route scope,
    immutable brief and full replayed prompt before using a ticket. Discard the
    reservation callback so replay cannot publish, classify or settle a pin.
    """
    project = _config(config_dir)[0]
    with _history(project) as db:
        missing = db.execute("""
            SELECT p.assignment_id,p.scope,p.goal_id,p.brief_hash,p.prompt_hash
            FROM pins p LEFT JOIN pin_work w USING(assignment_id)
            LEFT JOIN results r USING(assignment_id)
            LEFT JOIN reassessments a USING(assignment_id)
            WHERE w.assignment_id IS NULL AND
              (r.outcome IS NULL OR r.outcome!='verified' OR a.assignment_id IS NOT NULL)
        """).fetchall()
    found = {}
    for identity, scope, goal, brief_hash, prompt_hash in missing:
        if not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,219}", goal):
            continue
        original = assignment.parent / (goal + ".assignment.json")
        try:
            info = original.lstat()
            if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_nlink != 1:
                continue
            fields = _fields(original, _ASSIGNMENT)
            brief = fields.pop("brief")
            if (fields.pop("goal_id") != goal or _hash(brief) != brief_hash
                    or _hash([scope, goal]) != identity):
                continue
            role = fields["role"]
            header = _order_header(role, brief, project_key=_project_key(config_dir))
            for route in routes(role):
                original_scope = _scope(config_dir, route, fields)
                if _hash(original_scope) != scope:
                    continue
                _bound_role(config_dir, original_scope)
                if not _reader(config_dir, original_scope, brief) and not header:
                    continue
                replay = prepare(config_dir, route, original, reserve=[])
                if (replay["assignment_id"] == identity and replay["prompt_hash"] == prompt_hash
                        and hashlib.sha256(replay["prompt"].encode()).hexdigest() == prompt_hash
                        and replay["prompt"].startswith(brief + "\n\n")):
                    found[identity] = [goal, prompt_hash, work_hash(role, header[1] if header else "")]
                break
        except (ValueError, OSError):
            # A missing or changed order cannot prove a separate assignment.
            continue
    return found


_FOREGROUND_COMMANDS = (
    "\n\nRun checks in the foreground and wait for each command to finish. "
    "Avoid background jobs, detached processes and process substitution. "
    "For a comparison, write each result to a separate file in your temporary "
    "directory first, then run diff -q left.txt right.txt there."
)

_REVIEW_COMMANDS = _FOREGROUND_COMMANDS + (
    " Focus on the requested outcome, affected callers and unresolved findings. "
    "For each blocker, name the violated requirement or credible failure, evidence and material impact. "
    "Keep speculative improvements advisory. Reuse valid evidence for unchanged behavior. "
    "Keep required checks and report missing required evidence as HOLD."
)


def prepare(config_dir: Path, route: dict, assignment: Path, *, reserve=None, preview=None, intake=False, reassessments=None) -> dict:
    """Return the native prompt and an immutable ID for this goal and scope."""
    fields = _fields(assignment, _ASSIGNMENT)
    goal, brief = fields.pop("goal_id"), fields.pop("brief")
    if not re.fullmatch(r"[A-Za-z0-9._:/-]{1,256}", goal):
        raise GuidanceError("Expected a stable goal identifier.")
    scope = _scope(config_dir, route, fields)
    header = _order_header(fields["role"], brief, project_key=_project_key(config_dir))
    if preview is True and reserve is None and not _delivery_configured(config_dir):
        # A project can inspect a route without adopting direct delivery.
        # Never let unbound metadata create a reader exemption or a work order.
        if fields["role"] in ("SWE", "DEV") and not header:
            raise GuidanceError("Writer orders need a matching role and ticket in the first line.")
        return dict(goal_id=goal, proposal_only=True, dispatch_required=True,
                    native_actuation_authorized=False,
                    reason="Use the project's existing placement procedure.")
    if reserve is not None or (preview is not None and _delivery_configured(config_dir)):
        _bound_role(config_dir, scope)
        bound = True
    else:
        # Local guidance can run without a delivery configuration. It cannot
        # establish a reader exemption or a ticket without a bound role.
        try:
            bound = _configured_role(config_dir, scope) == fields["role"]
        except (direct.DirectRouteError, OSError):
            bound = False
    project = scope["project"]
    scope_id = _hash(scope)
    identity = _hash([scope_id, goal])
    if preview is True and fields["role"] in ("SWE", "DEV"):
        if not header:
            raise GuidanceError("Writer orders need a matching role and ticket in the first line.")
        # A route preview must neither publish an executable prompt nor
        # create a ledger. Issue manual guidance explicitly after placement.
        return dict(goal_id=goal, proposal_only=True, dispatch_required=True,
                    native_actuation_authorized=False,
                    reason="Use supervised dispatch for this assignment.")
    with _history(project) as db:
        pin = db.execute(
            "SELECT brief_hash, cutoff, profile, level, prompt_hash FROM pins WHERE assignment_id=?",
            (identity,),
        ).fetchone()
        if not pin and fields["role"] in ("SWE", "DEV") and not header:
            raise GuidanceError("Writer orders need a matching role and ticket in the first line.")
        if pin and pin[0] != _hash(brief):
            raise GuidanceError("The assignment brief differs from its pin.")
        if (not pin and callable(preview) and fields["role"] in ("SWE", "DEV")
                and preview(db, fields["role"], header[1])):
            # No prompt or new durable claim for an order that only the
            # supervised dispatcher can reserve. Manual orders still pin.
            return dict(goal_id=goal, proposal_only=True, dispatch_required=True,
                        native_actuation_authorized=False,
                        reason="Unsettled writer history. Use supervised fleet dispatch or reconcile the earlier order.")
        cutoff = (
            pin[1]
            if pin
            else db.execute("SELECT coalesce(max(sequence),0) FROM results").fetchone()[0]
        )
        reviewed = (
            db.execute(
                "SELECT coalesce(max(cutoff),0) FROM pin_reassessments WHERE assignment_id=?",
                (identity,),
            )
            if pin
            else db.execute(
                """SELECT coalesce(max(sequence),0) FROM reassessments
                   JOIN pins USING (assignment_id) WHERE scope=?""",
                (scope_id,),
            )
        ).fetchone()[0]
        # Keep the original goal, scope and order. Only the advice for new
        # assignments sees the revised assessment, once per settled goal.
        rows = db.execute(
            """
            SELECT profile, goal_id, level, outcome, r.evidence_hash,
                   a.original_evidence_hash, a.evidence_hash
            FROM results r JOIN pins USING (assignment_id)
            LEFT JOIN reassessments a ON a.assignment_id=r.assignment_id AND a.sequence<=?
            WHERE scope=? AND r.sequence<=? AND (r.outcome!='received' OR a.assignment_id IS NOT NULL)
            ORDER BY r.sequence DESC LIMIT 20
        """,
            (reviewed, scope_id, cutoff),
        )
        history = []
        for profile, past, level, outcome, digest, original, revised in reversed(rows.fetchall()):
            if revised is not None:
                if digest != original or outcome not in ("verified", "received"):
                    raise GuidanceError("The reassessed observation changed.")
                outcome, digest = "failed", revised
            history.append(
                dict(
                    profile=profile,
                    goal_id=past,
                    level=level,
                    outcome=outcome,
                    evidence_hash=digest,
                )
            )
        # Only Rust decides whether a lighter trial would start. On replay
        # its original level preserves the decision even after the trial ends.
        if pin:
            trial_pending = pin[3] == "guided"
        else:
            trial_pending = (
                db.execute(
                    """
                SELECT 1 FROM pins
                WHERE scope=? AND level='minimal' AND goal_id NOT IN (
                    SELECT goal_id FROM results JOIN pins USING (assignment_id)
                ) LIMIT 1
            """,
                    (scope_id,),
                ).fetchone()
                is not None
            )
        # Keep the original brief hash. The full sent prompt, including
        # the receiver check, is independently pinned by the evaluator.
        order = brief
        if reassessments:
            from . import successor
            order += "\n\n" + successor.report(reassessments)
        if intake:
            order += (f"\n\nBefore work, run python -I -B -m kontor_fleet accept --goal={goal} "
                      "using the trusted project interpreter and assigned config. Start only on "
                      "accepted for this child, parent, role, task and revision. Hold otherwise. "
                      "An accepted assignment requires no additional operator message.")
        request = dict(scope, goal_id=goal, history=history, trial_pending=trial_pending)
        # Reproduce an existing order byte for byte. Only new reviews must
        # receive the foreground instructions before their first command.
        review = fields["role"] in ("QA", "AUD")
        orders = [order] if not review or pin else []
        if review:
            if pin:
                orders.append(order + _FOREGROUND_COMMANDS)
            orders.append(order + _REVIEW_COMMANDS)
        for candidate in orders:
            body = _evaluate(dict(request, brief=candidate))
            values = (body["profile"], body["level"], body["prompt_hash"])
            if not pin or pin[2:] == values:
                break
        else:
            raise GuidanceError("Guidance changed for an existing assignment.")
        version = _scope_version(db, scope_id)

        def persist(connection):
            # Dispatch checks may take time. Publish the pin in the reservation
            # transaction only if no input to the decision has changed.
            if _scope_version(connection, scope_id) != version:
                raise GuidanceError("Assignment history changed before reservation. Retry.")
            if not pin:
                if fields["role"] in ("DEV", "SWE"):
                    digest = policy_content(config_dir, scope["policy_hash"])
                    if digest:
                        connection.execute("""CREATE TABLE IF NOT EXISTS writer_policy (
                            policy_hash TEXT PRIMARY KEY, content_hash TEXT NOT NULL)""")
                        connection.execute("INSERT OR IGNORE INTO writer_policy VALUES (?,?)",
                                           (scope["policy_hash"], digest))
                connection.execute(
                    "INSERT INTO pins VALUES (?,?,?,?,?,?,?,?)",
                    (identity, scope_id, goal, _hash(brief), cutoff, *values),
                )
                if reviewed:
                    connection.execute("INSERT INTO pin_reassessments VALUES (?,?)", (identity, reviewed))
            # Index the proven role even when a reader used a short title.
            # Existing pins still require exact replay of both hashes.
            reader = bound and _reader(config_dir, scope, brief)
            if bound and (header or reader) and body["prompt"].splitlines()[0] == brief.splitlines()[0]:
                work = (body["prompt_hash"], work_hash(fields["role"], header[1] if header else ""))
                prior = connection.execute("SELECT prompt_hash,work_hash FROM pin_work WHERE assignment_id=?",
                                   (identity,)).fetchone()
                if prior is None:
                    connection.execute("INSERT INTO pin_work VALUES (?,?,?)", (identity, *work))
                elif prior != work:
                    raise GuidanceError("Assignment work scope changed.")

        if reserve is None:
            persist(db)
        else:
            reserve.append(persist)
        return {**body, "assignment_id": identity}


def _lead_note(db: sqlite3.Connection, goal: str) -> dict:
    if not goal:
        return {}
    try:
        if not db.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
        ).fetchone():
            return {}
        job = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
    except sqlite3.Error:
        return {}
    if not job:
        return {}
    try:
        state = json.loads(job[0])
    except (TypeError, ValueError):
        return {}
    if isinstance(state, dict) and state.get("parent_delivery") is True:
        return {"note": _LEAD_CORRECTION_NOTE}
    return {}


def _review_owner() -> str | None:
    """Identify the live lead for reviews recovered from matching histories."""
    return os.environ.get("PASEO_AGENT_ID")


def _verify_supervised_result(db, fields, payload, *, replay=False, observed_rejection=None):
    """A supervised worker may never attest to its own work under an alias."""
    if not db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch'").fetchone():
        return
    row = db.execute("""SELECT d.body FROM pins p JOIN dispatch d ON p.goal_id=d.goal
                        WHERE p.assignment_id=?""", (fields["assignment_id"],)).fetchone()
    state = json.loads(row[0]) if row else {}
    if state.get("confirmation_review") and fields["outcome"] == "inconclusive":
        return
    correction = state.get("correction_proof") or {}
    attempt = (state.get("attempts") or [{}])[-1]
    review = state.get("delivery", {}).get("review")
    key = attempt.get("work_key") or []
    writer = key[:1] in (["SWE"], ["DEV"])
    failed_writer = writer and fields["outcome"] == "failed" and not replay
    challenge = state.get("plan_challenge")
    if not (review or correction or state.get("supervisor_scope") or challenge
            or attempt.get("consequential_writer") or failed_writer):
        return
    if state.get("phase") != "accepted":
        from .dispatch import _never_sent

        # A work-free refusal can release only its own unused reservation.
        # An uncertain send cannot become evidence for a successor.
        if (_never_sent(state) and fields["outcome"] == "failed"
                and fields["assignment_id"] == attempt.get("assignment_id")):
            if challenge and "epic" not in challenge and not replay:
                from . import plan_history

                order, = db.execute("SELECT goal_id FROM pins WHERE assignment_id=?", (fields["assignment_id"],)).fetchone()
                plan_history._pins(db, order, state)
                if not plan_history.work_free(db, order, state) or fields["executor"] != attempt.get("agent_id"):
                    raise GuidanceError("Require a proven refusal, stop or unissued work input for every attempt.")
            return
        raise GuidanceError("Reconcile supervised delivery before recording a result.")
    verifier = fields["verifier"]
    owner = (attempt.get("parent_input") or {}).get("owner")
    if challenge and fields["outcome"] == "verified":
        raise GuidanceError("For an architect report acknowledge receipt only. No verified verdict is available.")
    if (challenge and "epic" not in challenge and not replay and "original_evidence_hash" not in fields
            and (fields["outcome"] != "intervention" or payload.get("kind") not in ("retire-plan-v1", "retire-plan-v2"))):
        raise GuidanceError("Preserve the consultation until independently retired or acknowledged.")
    if review:
        # The original lead may verify receipt of the independent review.
        # The builder may neither perform nor verify that assignment.
        if (payload.get("revision") != review["revision"] or payload.get("role") != review["role"]
                or payload.get("verdict") not in (
                    "pass", "reject", "hold", "unreadable", "unconfirmed", "unconfirmed_reject")
                or ((payload["verdict"] in ("unconfirmed", "unconfirmed_reject")
                     or ("review_end" in state and payload["verdict"] == "pass"))
                    and (not owner or verifier != owner or owner != _review_owner()))
                # An adverse observation releases custody only. It cannot earn
                # credit, count as a worker failure or permit a repeat review.
                or (payload["verdict"] == "unconfirmed_reject" and fields["outcome"] != "intervention")
                or (fields["outcome"] == "inconclusive") != (
                    payload["verdict"] in ("hold", "unreadable", "unconfirmed"))
                or (fields["outcome"] != "verified" and payload["verdict"] == "pass")
                or fields["executor"] in (review["builder"], owner) or not attempt.get("accepted_id")):
            raise GuidanceError("Require the independent review role, revision and matching terminal verdict.")
        from . import lifecycle

        if "original_evidence_hash" not in fields:
            lifecycle.verify_reply(state, attempt, payload, settlement=db, replay=replay)
        elif payload["verdict"] != "reject":
            raise GuidanceError("Only a counterexample can reassess a review.")
        owner = review["builder"]
    mechanical = (review and observed_rejection and observed_rejection == _hash(state)
                  and not os.environ.get("PASEO_AGENT_ID") and payload["verdict"] == "reject"
                  and fields["outcome"] == "verified" and verifier == "kontor/observed-rejection@1"
                  and "original_evidence_hash" not in fields and state.get("reply_proof"))
    if (fields["assignment_id"] != attempt["assignment_id"] or fields["executor"] != attempt["agent_id"]
            or not mechanical and not re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", verifier)
            or verifier in (owner, correction.get("prior_owner"), correction.get("original_agent_id"))):
        raise GuidanceError("Require the assigned worker and an independent native verifier. "
                            "For an existing owner-recorded failure use confirm-failure-v1.")


def _reassess(db: sqlite3.Connection, fields: dict, digest: str, payload_hash: str) -> dict:
    """Append a counterexample to a verified result. It cannot reopen the goal."""
    from . import legacy

    identity = fields["assignment_id"]
    original = _sha(fields["original_evidence_hash"])
    path = Path(fields["original_evidence_path"])
    if fields["outcome"] != "failed" or not path.is_absolute():
        raise GuidanceError("Reassess an existing result only with evidence of failure.")
    prior, prior_digest = _json(path, _MAX_EVIDENCE_BYTES)
    row = db.execute(
        """SELECT outcome, evidence_hash FROM results JOIN pins USING (assignment_id)
           WHERE assignment_id=?""",
        (identity,),
    ).fetchone()
    if (
        row not in (("verified", original), ("received", original))
        or prior_digest != original
        or prior.get("assignment_id") != identity
        or prior.get("outcome") != row[0]
        or prior.get("executor") != fields["executor"]
    ):
        raise GuidanceError("The original receipt must match the assignment and executor.")
    previous = db.execute(
        "SELECT request_hash, evidence_hash FROM reassessments WHERE assignment_id=?", (identity,)
    ).fetchone()
    request = _hash(fields)
    if previous is not None and previous != (request, digest):
        raise GuidanceError("The assignment already has a different reassessment.")
    if previous is None:
        if db.execute("SELECT 1 FROM results WHERE payload_hash=?", (payload_hash,)).fetchone():
            raise GuidanceError("Reassessment requires new evidence.")
        try:
            db.execute(
                """INSERT INTO reassessments
                (assignment_id, original_evidence_hash, evidence_hash, payload_hash, request_hash)
                VALUES (?,?,?,?,?)""",
                (identity, original, digest, payload_hash, request),
            )
        except sqlite3.IntegrityError:
            raise GuidanceError("Evidence already recorded for a reassessment.") from None
    from . import handoff
    handoff.reassessed(db, fields)
    goal = db.execute("SELECT goal_id FROM pins WHERE assignment_id=?", (identity,)).fetchone()
    return {
        "assignment_id": identity,
        "original_evidence_hash": original,
        "outcome": "failed",
        "evidence_hash": digest,
        "recorded": previous is None,
        **_lead_note(db, goal[0] if goal else None),
        **legacy.park(db, goal[0], identity, digest),
    }


@contextmanager
def _review_write(db, goal, effect):
    """Mark just the checked statement inside _history's immediate transaction.

    No marker is committed, including on process loss. This is a compatibility
    check for older binaries, never a substitute for the caller's validation.
    """
    if not db.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='review_writes'"
    ).fetchone():
        yield
        return
    if not db.in_transaction:
        raise GuidanceError("Review write outside assignment transaction.")
    db.execute("INSERT INTO review_writes VALUES (?,?)", (goal, effect))
    try:
        yield
    finally:
        db.execute("DELETE FROM review_writes WHERE goal=?", (goal,))


_RECOVER = {"kind", "assignment_id", "goal_id", "brief", "prompt", "scope"}


def _recovery_request(fields):
    expected = {"recover-work-v1": _RECOVER, "propose-separation-v1": _SEPARATION,
                "separate-work-v1": _SEPARATION | {"review_assignment_id"},
                "propose-origin-v1": _ORIGIN,
                "confirm-origin-v1": _ORIGIN | {"review_assignment_id"},
                }
    kind = fields.get("kind")
    return isinstance(kind, str) and fields.keys() == expected.get(kind)


def _inventory(config_dir):
    """List unknown open pins for the ledger owner without reading native sessions."""
    project = _config(config_dir)[0]
    try:
        path = _state_file(project, create=False)
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
            db.execute("BEGIN")
            tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            where = []
            if "pin_work" in tables:
                where.append("NOT EXISTS (SELECT 1 FROM pin_work w WHERE w.assignment_id=p.assignment_id "
                             "AND w.prompt_hash=p.prompt_hash)")
            settled = "r.outcome='verified'"
            if "reassessments" in tables:
                settled += " AND NOT EXISTS (SELECT 1 FROM reassessments a WHERE a.assignment_id=p.assignment_id)"
            where.append("NOT EXISTS (SELECT 1 FROM results r WHERE r.assignment_id=p.assignment_id AND "
                         + settled + ")")
            rows = db.execute("SELECT p.assignment_id FROM pins p WHERE " + " AND ".join(where)
                              + " ORDER BY p.assignment_id")
            return dict(recorded=False, unclassified=[_sha(row[0]) for row in rows])
    except (OSError, sqlite3.Error):
        raise GuidanceError("Could not inspect the original guidance history.") from None


_SEPARATION = _RECOVER | {"separate_from", "owner", "basis_sha256"}
_ORIGIN = _RECOVER | {"original_ticket", "owner", "basis_sha256"}


def _original_policy(root, scope):
    raw = direct._fleet_bytes(root)
    if hashlib.sha256(raw).hexdigest() != scope["policy_hash"]:
        raise GuidanceError("Use fleet result --pin SNAPSHOT with the original retained fleet.")
    return raw


def model_vendors(raw, model):
    models = direct._mapping(direct._mapping(direct.load_settings(raw)).get("models"))
    return {direct._name(item.get("vendor")) for item in models.values()
            if direct._mapping(item).get("id") == model}


def _original_vendor(root, scope):
    vendors = model_vendors(_original_policy(root, scope), scope["model"])
    if len(vendors) != 1:
        raise GuidanceError("Unproven contributor vendor.")
    return vendors.pop()


def _challenge(identity, digest, ticket, owner_hash, basis, snapshot, vendor, origin):
    purpose = "CONFIRM-ORIGIN-V1" if origin else "SEPARATE-WORK-V1"
    return purpose + " " + _hash([purpose, identity, digest, ticket, owner_hash, basis, snapshot, vendor])


def _settlement(db, identity):
    return db.execute("""SELECT r.outcome,r.evidence_hash,a.evidence_hash FROM results r
                         LEFT JOIN reassessments a USING(assignment_id) WHERE r.assignment_id=?""",
                      (identity,)).fetchone()


def _reviewed_separation(db, review_id, ticket, owner_hash, marker, basis, vendor, *, parent=None):
    """Require a settled supervised AUD reply for this one owner decision."""
    fail = "Missing or changed independent separation review."
    result = _settlement(db, review_id)
    if not result or result[0] != "verified" or result[2] is not None:
        raise GuidanceError(fail)
    if not db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch' AND type='table'").fetchone():
        raise GuidanceError(fail)
    row = db.execute("""SELECT p.goal_id,p.prompt_hash,d.body FROM pins p
                        JOIN dispatch d ON d.goal=p.goal_id
                        JOIN pin_work w ON w.assignment_id=p.assignment_id
                        WHERE p.assignment_id=? AND w.prompt_hash=p.prompt_hash
                        AND w.work_hash=?""", (review_id, work_hash("AUD", ticket))).fetchone()
    if not row:
        raise GuidanceError(fail)
    goal, prompt, raw = row
    job = direct._mapping(json.loads(raw, object_pairs_hook=direct._unique))
    attempts = job.get("attempts")
    if not isinstance(attempts, list) or not attempts:
        raise GuidanceError(fail)
    attempt = direct._mapping(attempts[-1])
    proof = direct._mapping(job.get("reply_proof")).copy()
    seal = proof.pop("return_readback_sha256", None)
    reviewer = _text(attempt.get("agent_id"))
    if (job.get("phase") != "accepted" or job.get("audit_owner") != owner_hash
            or (parent is not None and job.get("audit_parent_proof") != parent)
            or job.get("audit_basis") != basis or job.get("audit_exclusion") != vendor
            or not job.get("watch_intent") or "review_supersession" in job
            or _hash(reviewer.casefold()) == owner_hash
            or attempt.get("work_key") != ["AUD", ticket]
            or attempt.get("assignment_id") != review_id or attempt.get("prompt_hash") != prompt
            or not attempt.get("accepted_id") or proof.get("input_id") != attempt["accepted_id"]
            or seal != _hash(proof) or proof.get("input_sha256") != prompt
            or not job.get("scope") or proof.get("scope") != job["scope"]
            or proof.get("assignment_id") != review_id or proof.get("goal_id") != goal
            or direct._mapping(proof.get("reviewer")).get("native_id") != reviewer
            or not (proof.get("terminal_event_sha256") or proof.get("terminal_commit_sha256"))
            or job.get("separation_review") != hashlib.sha256(marker.encode()).hexdigest()
            or proof.get("result_sha256") != job["separation_review"]):
        raise GuidanceError(fail)
    payload = dict(separation_review=job["separation_review"], return_readback_sha256=seal)
    if not db.execute("SELECT 1 FROM results WHERE assignment_id=? AND payload_hash=?",
                      (review_id, _hash(payload))).fetchone():
        raise GuidanceError(fail)
    # Old decisions did not bind the parent session. Their seals cannot
    # match this version and remain visible as history for a fresh audit.
    return _hash([seal, result, job.get("audit_parent_proof")])


def _separate(db, fields, role, identity, goal, digest, root, parent):
    """Keep independent scope evidence separate from the original order and outcome."""
    origin = "original_ticket" in fields
    ticket = _text(fields["original_ticket" if origin else "separate_from"])
    owner = _text(fields["owner"])
    if owner != os.environ.get("PASEO_AGENT_ID"):
        raise GuidanceError("The live audit parent must confirm this decision.")
    title = fields["brief"].splitlines()[0]
    key = _project_key(root)
    if key is None:
        raise GuidanceError("An independent scope review requires the tracker project key.")
    pattern = re.compile(r"\b" + re.escape(key) + r"-[0-9]+\b")
    mentions = set(pattern.findall(title))
    # Prose can contradict an independent claim, never establish one. A
    # complete, bound header already has the stronger recover-work route.
    conflict = bool(mentions - {ticket}) if origin else ticket in mentions
    if (role not in ("DEV", "SWE") or conflict or _order_header(role, title, project_key=key)
            or not pattern.fullmatch(ticket) or owner.strip() != owner
            or db.execute("SELECT 1 FROM pin_work WHERE assignment_id=?", (identity,)).fetchone()):
        raise GuidanceError("Only an unclassified original writer can request separation.")
    # A dispatched job already has a placement owner and an original scope.
    if db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'").fetchone():
        if db.execute("SELECT 1 FROM dispatch WHERE goal=?", (goal,)).fetchone():
            raise GuidanceError("Reconcile the original dispatch instead.")
    _bound_role(root, fields["scope"])
    vendor = _original_vendor(root, fields["scope"])
    snapshot = _hash(_settlement(db, identity))
    owner_hash, basis = _hash(owner.casefold()), _sha(fields["basis_sha256"])
    marker = _challenge(identity, digest, ticket, owner_hash, basis, snapshot, vendor, origin)
    if fields["kind"] in ("propose-separation-v1", "propose-origin-v1"):
        return dict(recorded=False, review_response=marker, exclude_vendor=vendor)
    review_id = _sha(fields["review_assignment_id"])
    seal = _reviewed_separation(db, review_id, ticket, owner_hash, marker, basis, vendor,
                                parent=_sha(parent))
    # Keep the previous experimental table untouched. Its receipts lack vendor
    # and evidence binding and cannot qualify an order under this contract.
    db.execute("""CREATE TABLE IF NOT EXISTS reviewed_work (
        assignment_id TEXT, prompt_hash TEXT, task TEXT, origin INTEGER, snapshot TEXT,
        owner_hash TEXT, basis TEXT, vendor TEXT, review_id TEXT PRIMARY KEY, receipt TEXT)""")
    values = (identity, digest, ticket, int(origin), snapshot, owner_hash, basis, vendor, review_id, seal)
    previous = db.execute("SELECT * FROM reviewed_work WHERE review_id=?", (review_id,)).fetchone()
    if previous is None:
        known, excluded = _effective_reviews(db, identity, digest)
        if ((origin and (ticket in excluded or known not in (None, ticket)))
                or (not origin and known == ticket)):
            raise GuidanceError("Conflicting reviewed assignment history.")
        db.execute("INSERT INTO reviewed_work VALUES (?,?,?,?,?,?,?,?,?,?)", values)
    elif previous != values:
        raise GuidanceError("Separation review already used.")
    return dict(recorded=False, separated=previous is None and not origin,
                classified=previous is None and origin, assignment_id=identity)


def _effective_reviews(db, identity, prompt):
    """Read the same live facts when proposing a change and using a decision."""
    known, excluded = None, set()
    if not db.execute("SELECT 1 FROM sqlite_master WHERE name='reviewed_work' AND type='table'").fetchone():
        return known, excluded
    current = _hash(_settlement(db, identity))
    rows = db.execute("""SELECT task,origin,snapshot,owner_hash,basis,vendor,review_id,receipt
                         FROM reviewed_work WHERE assignment_id=? AND prompt_hash=?""",
                      (identity, prompt))
    for task, origin, snapshot, owner_hash, basis, vendor, review_id, receipt in rows:
        if snapshot != current:
            continue
        review = _settlement(db, review_id)
        if not review or review[0] != "verified" or review[2] is not None:
            continue
        marker = _challenge(identity, prompt, task, owner_hash, basis, snapshot, vendor, origin)
        if receipt != _reviewed_separation(db, review_id, task, owner_hash, marker, basis, vendor):
            continue
        if origin:
            if known not in (None, task):
                raise GuidanceError("Conflicting reviewed assignment history.")
            known = task
        else:
            excluded.add(task)
    if known in excluded:
        raise GuidanceError("Conflicting reviewed assignment history.")
    return known, excluded


def reviewed_origin(db, identity, prompt):
    """A positive, current audit of the original order, never an inferred ticket."""
    return _effective_reviews(db, identity, prompt)[0]


def separated(db, identity, prompt, ticket):
    """A proven origin protects its own ticket. Negative proof covers only one other ticket."""
    known, excluded = _effective_reviews(db, identity, prompt)
    return known != ticket if known is not None else ticket in excluded


def _recover_work(config_dir: Path, result: Path) -> dict:
    """Restore only a derived index. Never accept a replacement ticket or a verdict."""
    fields, _ = _json(result, _MAX_EVIDENCE_BYTES, private=True)
    if not _recovery_request(fields):
        raise GuidanceError("Expected original assignment evidence.")
    identity, goal = _sha(fields["assignment_id"]), _text(fields["goal_id"])
    brief, prompt = _text(fields["brief"]), _text(fields["prompt"])
    project = _config(config_dir)[0]
    # Both files must belong to the local ledger owner. Restoring the
    # original work index never re-routes or creates an assignment.
    _state_file(project, create=False)
    parent = None
    if fields["kind"] in ("confirm-origin-v1", "separate-work-v1"):
        from . import supervision

        owner = _text(fields["owner"])
        if owner != os.environ.get("PASEO_AGENT_ID"):
            raise GuidanceError("The live audit parent must confirm this decision.")
        # Use the historical commitment only for its original review and owner.
        # The locked comparison below still requires the very same pin.
        from . import delivery
        expected = None
        with delivery._snapshot(project) as db:
            if db and db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'").fetchone():
                row = db.execute("""SELECT d.body FROM pins p JOIN dispatch d ON d.goal=p.goal_id
                                    WHERE p.assignment_id=?""", (_sha(fields["review_assignment_id"]),)).fetchone()
                if row:
                    job = direct._mapping(json.loads(row[0], object_pairs_hook=direct._unique))
                    if job.get("audit_owner") == _hash(owner.casefold()):
                        expected = job.get("audit_parent_proof")
        parent = supervision.parent_identity(owner, expected)
    with _history(project) as db:
        row = db.execute("SELECT scope,brief_hash,prompt_hash FROM pins WHERE assignment_id=? AND goal_id=?",
                         (identity, goal)).fetchone()
        digest = hashlib.sha256(prompt.encode()).hexdigest()
        if (not row or _hash([row[0], goal]) != identity or row[1:] != (_hash(brief), digest)
                or not prompt.startswith(brief + "\n\n")):
            raise GuidanceError("Original assignment, brief and prompt must match the same pin.")
        scope = direct._mapping(fields["scope"])
        if _hash(scope) != row[0] or scope.get("project") != project:
            raise GuidanceError("Original role and assignment scope must match the pin and title.")
        role = _text(scope.get("role"))
        if fields["kind"] != "recover-work-v1":
            return _separate(db, fields, role, identity, goal, digest, config_dir, parent)
        header = _order_header(role, brief, project_key=_project_key(config_dir))
        _original_policy(config_dir, scope)
        _bound_role(config_dir, scope)
        if not _reader(config_dir, scope, brief) and not header:
            if " • " in brief.splitlines()[0]:
                raise GuidanceError("Original role and assignment scope must match the pin and title.")
            raise GuidanceError("Original order has no proven role and ticket. Hold for its owner.")
        work = (digest, work_hash(role, header[1] if header else ""))
        prior = db.execute("SELECT prompt_hash,work_hash FROM pin_work WHERE assignment_id=?",
                           (identity,)).fetchone()
        if prior is None:
            db.execute("INSERT INTO pin_work VALUES (?,?,?)", (identity, *work))
        elif prior != work:
            raise GuidanceError("Assignment work scope changed.")
        return dict(assignment_id=identity, recovered=prior is None, recorded=False)


def record(config_dir: Path, result: Path, *, observed_rejection=None) -> dict:
    """Settle once or append an adverse reassessment. Exact retries are no-ops."""
    from . import legacy

    request, _ = _json(result, _MAX_EVIDENCE_BYTES, recovery=True)
    if request.get("kind") in ("contain-attempt-v1", "reconcile-attempt-v1"):
        from . import containment, late_evidence

        try:
            if request["kind"] == "reconcile-attempt-v1":
                return late_evidence.reconcile(config_dir, request)
            return containment.record(config_dir, request)
        except (KeyError, TypeError, OSError, IndexError, AttributeError):
            raise GuidanceError("Missing or malformed recovery evidence.") from None
    if request == {"kind": "inventory-work-v1"}:
        return _inventory(config_dir)
    if request.get("kind") in ("confirm-failure-v1", "propose-failure-confirmation-v1"):
        from . import confirmation

        if request.get("kind") == "propose-failure-confirmation-v1":
            return confirmation.propose(config_dir, request)
        return confirmation.record(config_dir, request)
    if _recovery_request(request):
        return _recover_work(config_dir, result)
    if request.keys() not in (_RESULT, _REASSESSMENT):
        raise GuidanceError("Unexpected or missing guidance fields.")
    fields = {k: _text(v) for k, v in request.items()}
    identity = _sha(fields["assignment_id"])
    outcome = fields["outcome"]
    evidence = Path(fields["evidence_path"])
    if (
        outcome not in _OUTCOMES | {"received"}
        or not evidence.is_absolute()
        or fields["executor"].strip().casefold() == fields["verifier"].strip().casefold()
    ):
        raise GuidanceError("Expected an independent result and an absolute evidence path.")
    receipt, digest = _json(evidence, _MAX_EVIDENCE_BYTES)
    payload = receipt.pop("evidence", None)
    expected = {
        k: v for k, v in fields.items() if k not in ("evidence_path", "original_evidence_path")
    }
    if receipt != expected or not isinstance(payload, dict) or not payload:
        raise GuidanceError("Evidence does not match the independent result.")
    payload_hash = _hash(payload)
    project, _ = _config(config_dir)
    # Inspect the actual independent session outside the write transaction.
    # Only a new positive confirmation requires live identity. A later caller
    # can still obtain a readback of an identical settled result.
    initial = None
    retirement = payload.get("kind") in ("retire-plan-v1", "retire-plan-v2")
    if retirement:
        from . import plan_retirement

        retirement_witness = plan_retirement.witness(config_dir, project, fields, payload)
    if outcome == "received":
        from . import architect
        if "original_evidence_hash" in fields:
            raise GuidanceError("A receipt cannot reassess another result.")
        witness = architect.witness(config_dir, project, fields, payload)
    if outcome == "verified" and "initial_qa_receipt" in payload:
        from . import team

        initial = team.witness(config_dir, project, identity)
    prepared = None
    if (outcome in ("verified", "failed") and "original_evidence_hash" not in fields
            and "revision" in payload):
        from . import integration

        # A failure may still deliver authentic generated files. Resolve their
        # actual inputs outside the write lock, never from the result payload.
        try:
            prepared = integration.prepare_result(project, identity, payload)
        except (OSError, ValueError, RuntimeError, KeyError, TypeError):
            if outcome != "failed":
                raise
    live_verifier = delegated = None
    if (outcome == "verified" and "confirmation_review" in payload
            and fields["verifier"] == os.environ.get("PASEO_AGENT_ID")):
        from . import delegation

        try:
            live_verifier, delegated = delegation.verifier_session(config_dir, fields["verifier"], identity)
        except (OSError, ValueError, RuntimeError, sqlite3.Error, KeyError, TypeError, IndexError):
            pass
    with _history(project) as db:
        from . import containment
        containment.settlement(db, identity)
        if "original_evidence_hash" in fields:
            previous = db.execute(
                "SELECT request_hash, evidence_hash FROM reassessments WHERE assignment_id=?",
                (identity,),
            ).fetchone()
            _verify_supervised_result(db, fields, payload, replay=previous == (_hash(fields), digest))
            return _reassess(db, fields, digest, payload_hash)
        row = db.execute(
            """
            SELECT goal_id, request_hash, evidence_hash FROM pins LEFT JOIN results USING (assignment_id)
            WHERE assignment_id=?
        """,
            (identity,),
        ).fetchone()
        if row is None:
            raise GuidanceError("Unknown guidance assignment.")
        goal, previous, _ = row
        if previous is not None and row[1:] != (_hash(fields), digest):
            raise GuidanceError("The assignment already has a different result.")
        if outcome == "received":
            if previous is None:
                architect.acknowledge(db, witness)
        else:
            _verify_supervised_result(db, fields, payload, replay=previous is not None,
                                      observed_rejection=observed_rejection)
        if retirement and previous is None:
            plan_retirement.retain(db, fields, digest, payload, retirement_witness)
        inconclusive_marker = None
        if previous is None:
            # A continuation may have reached the worker before its reply
            # reached us. Keep the slot until the exact input is reconciled.
            if db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
            ).fetchone():
                job = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
                state = json.loads(job[0]) if job else {}
                if state.get("confirmation_review") and outcome == "inconclusive":
                    from . import confirmation

                    inconclusive_marker = confirmation.validate_inconclusive(
                        db, project, goal, state, fields, payload, digest
                    )
                if outcome == "verified" and state.get("attempts"):
                    from . import lifecycle, team

                    team.require_initial(db, state, fields, payload, initial, project=project)
                    lifecycle.writer_result(state, payload, db=db, prepared=prepared)
                elif outcome == "failed" and prepared and state.get("phase") == "accepted":
                    from . import lifecycle

                    # Recheck custody and the exact pair in this transaction.
                    # Losing that proof must never suppress a negative receipt.
                    with suppress(OSError, ValueError, RuntimeError, KeyError, TypeError):
                        lifecycle.writer_result(state, payload, db=db, prepared=prepared)
                if outcome == "verified" and (state.get("delivery") or {}).get("lifecycle"):
                    from . import handoff
                    handoff.retain(db, goal, state, fields, payload)
                if (outcome == "failed" and state.get("phase") == "accepted" and state.get("attempts")
                        and not (state.get("delivery") or {}).get("review")):
                    from . import review_history
                    review_history.retain_review(db, state, fields, writer_goal=goal)
                if (state.get("delivery") or {}).get("review"):
                    from . import quality
                    quality.capture(db, identity, state, payload)
                    if state["phase"] == "accepted":
                        from . import lifecycle
                        lifecycle.retain_review(db, state, fields)
                if state.get("separation_review") and outcome == "verified":
                    attempt = state["attempts"][-1]
                    proof = state.get("reply_proof") or {}
                    verifier = fields["verifier"]
                    try:
                        canonical = str(uuid.UUID(verifier, version=4))
                    except ValueError:
                        canonical = None
                    if canonical != verifier or _hash(verifier) == state.get("audit_owner"):
                        raise GuidanceError("Use an independent verifier's full native ID.")
                    if (fields["executor"] != attempt.get("agent_id")
                            or identity != attempt.get("assignment_id")
                            or proof.get("result_sha256") != state["separation_review"]
                            or not proof.get("return_readback_sha256")
                            or payload != dict(separation_review=state["separation_review"],
                                               return_readback_sha256=proof["return_readback_sha256"])):
                        raise GuidanceError("Verify the exact observed separation decision.")
                if state.get("confirmation_review") and outcome == "verified":
                    from . import confirmation

                    if not state.get("confirmation_findings"):
                        raise GuidanceError("Require receipt-bound original findings.")
                    confirmation.check_reviews(db, state["confirmation_failure"], goal)
                    attempt = state["attempts"][-1]
                    proof = state.get("reply_proof") or {}
                    verifier = fields["verifier"]
                    try:
                        canonical = str(uuid.UUID(verifier, version=4))
                    except ValueError:
                        canonical = None
                    original_executor = None
                    failure = state.get("confirmation_failure")
                    if isinstance(failure, str):
                        source = db.execute(
                            """SELECT d.body FROM pins p JOIN dispatch d ON p.goal_id=d.goal
                               WHERE p.assignment_id=?""",
                            (failure,),
                        ).fetchone()
                        if source and isinstance(source[0], str):
                            try:
                                prior_state = json.loads(source[0])
                            except (TypeError, ValueError):
                                prior_state = {}
                            attempts = (
                                prior_state.get("attempts")
                                if isinstance(prior_state, dict)
                                else None
                            )
                            if (
                                isinstance(attempts, list)
                                and attempts
                                and isinstance(attempts[-1], dict)
                                and isinstance(attempts[-1].get("agent_id"), str)
                            ):
                                original_executor = attempts[-1]["agent_id"]
                    if (
                        canonical != verifier
                        or _hash(verifier.casefold()) == state.get("confirmation_owner")
                        or (
                            original_executor is not None
                            and _hash(verifier.casefold())
                            == _hash(original_executor.casefold())
                        )
                    ):
                        raise GuidanceError("Use an independent verifier's full native ID.")
                    bound = {
                        key: value
                        for key, value in proof.items()
                        if key != "return_readback_sha256"
                    }
                    seal = proof.get("return_readback_sha256")
                    reviewer = proof.get("reviewer")
                    if (
                        state.get("phase") != "accepted"
                        or fields["executor"] != attempt.get("agent_id")
                        or identity != attempt.get("assignment_id")
                        or not proof.get("reproduction_sha256")
                        or proof.get("result_sha256") != state["confirmation_review"]
                        or not isinstance(seal, str)
                        or _hash(bound) != seal
                        or proof.get("input_id") != attempt.get("accepted_id")
                        or proof.get("input_sha256") != attempt.get("prompt_hash")
                        or proof.get("assignment_id") != identity
                        or proof.get("goal_id") != goal
                        or not isinstance(reviewer, dict)
                        or reviewer.get("native_id") != attempt.get("agent_id")
                        or not (
                            proof.get("terminal_event_sha256")
                            or proof.get("terminal_commit_sha256")
                        )
                        or payload
                        != dict(
                            confirmation_review=state["confirmation_review"],
                            return_readback_sha256=seal,
                        )
                    ):
                        raise GuidanceError(
                            "Verify the exact observed failure confirmation reply."
                        )
                    if not live_verifier:
                        raise GuidanceError("The independent verifier must record this result in their live session.")
                    if delegated:
                        delegation.recheck_result(db, project, delegated, verifier, identity, seal, digest)
                    confirmation.retain_verifier(db, live_verifier, identity, verifier, digest, payload)
                if "review_supersession" in state:
                    if (
                        state["phase"] != "superseded"
                        or outcome == "verified"
                        or state["attempts"][-1]["assignment_id"] != identity
                        or payload.get("review_supersession_sha256")
                        != _sha(state["review_supersession"])
                    ):
                        raise GuidanceError(
                            "A superseded review requires its non-verdict evidence."
                        )
                elif "review_binding" in state and (
                    "supersession_intent" in state
                    or not state.get("review_send_sha256")
                    or not state.get("reply_proof")
                    or state["reply_proof"]["assignment_id"] != identity
                ):
                    raise GuidanceError("Reconcile the bound review input before settlement.")
                if state.get("phase") == "resuming":
                    raise GuidanceError("Reconcile the reserved continuation before settlement.")
            # One final observation per stable goal, including a fallback
            # routed to another model, role, or policy in this project.
            if db.execute(
                """
                SELECT 1 FROM results JOIN pins USING (assignment_id)
                WHERE goal_id=? LIMIT 1
            """,
                (goal,),
            ).fetchone():
                raise GuidanceError("This goal already has a final result.")
            if db.execute(
                "SELECT 1 FROM reassessments WHERE payload_hash=?", (payload_hash,)
            ).fetchone():
                raise GuidanceError("Evidence already recorded for a reassessment.")
            try:
                with _review_write(db, goal, "result"):
                    db.execute(
                        """INSERT INTO results
                        (assignment_id, outcome, evidence_hash, payload_hash, request_hash)
                        VALUES (?,?,?,?,?)""",
                        (identity, outcome, digest, payload_hash, _hash(fields)),
                    )
                    if inconclusive_marker is not None:
                        confirmation.mark_inconclusive(
                            db, goal, state, inconclusive_marker
                        )
            except sqlite3.IntegrityError:
                raise GuidanceError("Evidence already recorded for another assignment.") from None
        return {
            "assignment_id": identity,
            "outcome": outcome,
            "evidence_hash": digest,
            "recorded": previous is None,
            **_lead_note(db, goal),
            **(legacy.park(db, goal, identity, digest) if outcome == "failed" else {}),
        }

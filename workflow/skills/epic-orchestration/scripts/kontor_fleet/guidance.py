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
from collections.abc import Iterator
from contextlib import closing, contextmanager
from pathlib import Path

from . import direct

_ASSIGNMENT = {"goal_id", "role", "operation", "risk", "brief"}
_RESULT = {"assignment_id", "outcome", "executor", "verifier", "evidence_path"}
_OUTCOMES = {"verified", "failed", "intervention", "inconclusive"}
_LEVELS = {"minimal", "guided", "structured"}
_DEFAULTS = {"minimum": "minimal", "revision": "1", "verified_streak": 2}
_MAX_EVIDENCE_BYTES = 1024 * 1024


class GuidanceError(ValueError):
    """An assignment or its independent result could not be verified."""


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
        root = config_dir.resolve(strict=True)
        path = direct._reference(root, "orchestration/orchestration.yml")
        data = direct._mapping(direct.yaml.load(path.read_bytes(), Loader=direct._UniqueKeyLoader))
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
            try:
                (root / "orchestration/tooling.yml").lstat()
            except FileNotFoundError:
                return identity, settings
            path = direct._reference(root, "orchestration/tooling.yml")
            tooling = direct._mapping(
                direct.yaml.load(path.read_bytes(), Loader=direct._UniqueKeyLoader)
            )
            # Keep existing empty-settings pins. Never hide a type error such
            # as 2.0 in place of 2 from the native evaluator.
            settings = dict(direct._mapping(tooling.get("guidance", {})))
            for key, default in _DEFAULTS.items():
                if type(settings.get(key)) is type(default) and settings[key] == default:
                    del settings[key]
        return identity, settings
    except (OSError, TypeError, ValueError, direct.yaml.YAMLError):
        raise GuidanceError("Cannot verify the selected guidance configuration.") from None


def _json(path: Path, limit: int = 128 * 1024) -> tuple[dict, str]:
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as source:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
                raise GuidanceError("Expected a bounded regular file.")
            raw = source.read(limit + 1)
            if len(raw) != info.st_size:
                raise GuidanceError("The file changed while reading.")
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=direct._unique)
        return direct._mapping(value), hashlib.sha256(raw).hexdigest()
    except (OSError, ValueError, RecursionError):
        raise GuidanceError("Expected a regular file containing one JSON object.") from None


def _fields(path: Path, expected: set[str]) -> dict[str, str]:
    fields, _ = _json(path)
    if fields.keys() != expected:
        raise GuidanceError("Unexpected or missing guidance fields.")
    return {k: _text(v) for k, v in fields.items()}


def _state_file(project: str) -> Path:
    base = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    if not base.is_absolute():
        raise GuidanceError("Expected an absolute state directory.")
    root = base / "kontor"
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.is_symlink():
        raise GuidanceError("Cannot use a linked state directory.")
    folder = root / "guidance"
    folder.mkdir(mode=0o700, exist_ok=True)
    info = folder.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise GuidanceError("Expected a private guidance directory.")
    path = folder / f"{project}.sqlite3"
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
            yield db
    except (OSError, sqlite3.Error):
        raise GuidanceError("Could not safely access the local guidance history.") from None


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


def prepare(config_dir: Path, route: dict, assignment: Path) -> dict:
    """Return the native prompt and an immutable ID for this goal and scope."""
    fields = _fields(assignment, _ASSIGNMENT)
    goal, brief = fields.pop("goal_id"), fields.pop("brief")
    if not re.fullmatch(r"[A-Za-z0-9._:/-]{1,256}", goal):
        raise GuidanceError("Expected a stable goal identifier.")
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
    scope_id = _hash(scope)
    identity = _hash([scope_id, goal])
    with _history(project) as db:
        pin = db.execute(
            "SELECT brief_hash, cutoff, profile, level, prompt_hash FROM pins WHERE assignment_id=?",
            (identity,),
        ).fetchone()
        if pin and pin[0] != _hash(brief):
            raise GuidanceError("The assignment brief differs from its pin.")
        cutoff = (
            pin[1]
            if pin
            else db.execute("SELECT coalesce(max(sequence),0) FROM results").fetchone()[0]
        )
        rows = db.execute(
            """
            SELECT profile, goal_id, level, outcome, evidence_hash
            FROM results JOIN pins USING (assignment_id)
            WHERE scope=? AND sequence<=? ORDER BY sequence DESC LIMIT 20
        """,
            (scope_id, cutoff),
        )
        keys = [field[0] for field in rows.description]
        history = [dict(zip(keys, row)) for row in reversed(rows.fetchall())]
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
        body = _evaluate(
            {
                **scope,
                "goal_id": goal,
                "brief": brief,
                "history": history,
                "trial_pending": trial_pending,
            }
        )
        values = (body["profile"], body["level"], body["prompt_hash"])
        if pin and pin[2:] != values:
            raise GuidanceError("Guidance changed for an existing assignment.")
        if not pin:
            db.execute(
                "INSERT INTO pins VALUES (?,?,?,?,?,?,?,?)",
                (identity, scope_id, goal, _hash(brief), cutoff, *values),
            )
        return {**body, "assignment_id": identity}


def record(config_dir: Path, result: Path) -> dict:
    """Accept one independent JSON receipt per pin. Exact retries are no-ops."""
    fields = _fields(result, _RESULT)
    identity = _sha(fields["assignment_id"])
    outcome = fields["outcome"]
    evidence = Path(fields["evidence_path"])
    if (
        outcome not in _OUTCOMES
        or not evidence.is_absolute()
        or fields["executor"].strip().casefold() == fields["verifier"].strip().casefold()
    ):
        raise GuidanceError("Expected an independent result and an absolute evidence path.")
    receipt, digest = _json(evidence, _MAX_EVIDENCE_BYTES)
    payload = receipt.pop("evidence", None)
    if (
        receipt != {k: v for k, v in fields.items() if k != "evidence_path"}
        or not isinstance(payload, dict)
        or not payload
    ):
        raise GuidanceError("Evidence does not match the independent result.")
    project, _ = _config(config_dir)
    with _history(project) as db:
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
        if previous is None:
            # A continuation may have reached the worker before its reply
            # reached us. Keep the slot until the exact input is reconciled.
            if db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'"
            ).fetchone():
                job = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
                if job and json.loads(job[0]).get("phase") == "resuming":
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
            try:
                db.execute(
                    """INSERT INTO results
                    (assignment_id, outcome, evidence_hash, payload_hash, request_hash)
                    VALUES (?,?,?,?,?)""",
                    (identity, outcome, digest, _hash(payload), _hash(fields)),
                )
            except sqlite3.IntegrityError:
                raise GuidanceError("Evidence already recorded for another assignment.") from None
        return {
            "assignment_id": identity,
            "outcome": outcome,
            "evidence_hash": digest,
            "recorded": previous is None,
        }

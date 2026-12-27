#!/usr/bin/env python3
"""Owner-scoped Direct checkpoints, journal recovery and review handoffs.

The caller supplies verified context and handles runtime authorization.
The plan and supervision profile are bound as immutable inputs.
"""

import argparse
from collections import Counter
import contextlib
import datetime as dt
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
from typing import Iterator, NamedTuple, cast
import uuid

MAX_BYTES = 262144
MAX_SOURCE_BYTES = 2097152
MAX_EVENTS = 1000
MAX_RETIRED_EVENTS = 1024
MAX_JOURNAL_RECORD_BYTES = 24576
JOURNAL_BUCKET_SIZE = 8
MAX_REFUSAL_RECORD_BYTES = 16384
MAX_REFUSAL_LEDGER_READ = 4194304
MAX_REFUSAL_RECORDS = 5000
REFUSAL_LEDGER = "refusals.jsonl"
REFUSAL_SCHEMA = "kontor/tpm-refusal@1"
REFUSAL_CODE = re.compile(r"[a-z][a-z0-9_]{1,63}")
REFUSAL_RULES = (
    ("invalid refusal code", "invalid_request"),
    ("stale expected revision", "stale_revision"),
    ("stale expected digest", "stale_digest"),
    ("stale migration checkpoint", "stale_migration"),
    ("event id reused with a different payload", "event_id_conflict"),
    ("event id is retired by migration", "event_id_retired"),
    ("event id already consumed", "event_id_consumed"),
    ("event journal is full", "journal_full"),
    ("checkpoint requires a qualified journal", "journal_unqualified"),
    ("rollover ", "rollover_refused"),
    ("direct review ", "direct_review_refused"),
    ("foreign owner cannot modify this checkpoint", "owner_mismatch"),
    ("heartbeat target is not the current owner", "owner_mismatch"),
    ("closed owner cannot perform delivery effects", "closed_owner"),
    ("only paused/transferred checkpoints may resume", "resume_state"),
    ("completed checkpoint cannot transfer", "transfer_completed"),
    ("checkpoint already exists", "checkpoint_exists"),
    ("this helper cannot govern a Kontor workflow", "surface_refused"),
    ("governed checkpoints belong to Kontor", "surface_refused"),
    ("plan must select Paseo-direct only", "surface_refused"),
    ("binding drift; authorized rebind required", "binding_drift"),
    ("overdue blocker ", "overdue_blocker"),
    ("state directory must be owner-only", "unsafe_state_permissions"),
    ("state file must be private and unlinked", "unsafe_state_file"),
    ("state must be a physical absolute directory", "unsafe_state_path"),
    ("input paths must be absolute", "invalid_input_path"),
    ("control characters are forbidden", "invalid_input"),
    ("invalid or oversized text", "invalid_input"),
    ("unsupported checkpoint schema", "unsupported_schema"),
    ("unsupported checkpoint data field", "invalid_data"),
    ("checkpoint exceeds size limit", "oversize"),
    ("document exceeds size limit", "oversize"),
    ("input exceeds size limit", "oversize"),
    ("progress summary exceeds size limit", "oversize"),
    ("state file exceeds size limit", "oversize"),
    ("migrated checkpoint exceeds size limit", "oversize"),
    ("invalid refusal limit", "invalid_request"),
    ("unrecognized arguments", "invalid_request"),
    ("the following arguments are required", "invalid_request"),
    ("invalid choice", "invalid_request"),
    ("argument ", "invalid_request"),
    ("journal_missing", "journal_missing"),
    ("journal_corrupt", "journal_corrupt"),
    ("unsupported_journal", "unsupported_journal"),
    ("owner_mismatch", "owner_mismatch"),
    ("stale_checkpoint", "stale_checkpoint"),
    ("invalid_request", "invalid_request"),
)
HEX = "0123456789abcdef"
# Canonical surface is `paseo` (config/orchestration/orchestration.yml
# orchestration_surface); `paseo-direct` is the legacy spelling,
# accepted on read (existing checkpoints/plans) and normalized on init.
PASEO_SURFACE = "paseo"
PASEO_SURFACE_VALUES = {PASEO_SURFACE, "paseo-direct"}
STATUSES = {"active", "blocked", "paused", "completed", "transferred"}
CLOSED = {"paused", "completed", "transferred"}
STATE_KEYS = {
    "schema_version",
    "epic",
    "surface",
    "owner",
    "bindings",
    "revision",
    "status",
    "updated_at",
    "parent_digest",
    "events",
    "data",
    "authority_reference",
}
REVIEW_LINK = "direct_review_sha256"
OWNER_CUTOVER = "owner_cutover_version"
OWNER_CUTOVER_VERSION = 1
OPTIONAL_STATE_KEYS = {"retired_events", "journal", REVIEW_LINK, OWNER_CUTOVER}
DATA_KEYS = {
    "summary",
    "active_work",
    "next_actions",
    "blockers",
    "artifact_refs",
    "heartbeat_id",
    "liveness_id",
    "wake_registrations",
}
PROVIDER_SESSION = re.compile(r"ses_[A-Za-z0-9]{8,128}")
B1_EVENT_ID = re.compile(r"b1-signal:[0-9a-f]{64}")
BLOCKER_OPTIONAL = {"class", "due_at", "rung", "artifact", "key"}
BLOCKER_CLASSES = {"dependency", "authority", "environmental", "procedural", "design", "quality"}
MAX_BLOCKER_PARENTS = 5000


REVIEW_HEAD = "direct-review-head.json"
# Includes the complete first record and a 200-character event ID, which
# canonical JSON can escape to 2,400 bytes.
MAX_REVIEW_HEAD_BYTES = 8192
REVIEW_RECORD_FIELDS = {
    "assignment",
    "previous",
    "claims",
    "association",
    "receipt",
    "evidence",
    "disposition",
}
REVIEW_ENABLED = "direct-review-enabled"
REVIEW_MARKER = b"kontor/direct-review@1\n"
REVIEW_ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.:/-]{0,199}")
REVIEW_OPEN = {"awaiting_association", "waiting", "received", "superseded"}
SUPERSESSION = "supersession_sha256"
REPLACEMENT_PINS = (
    "task",
    "gate",
    "original_base_head",
    "original_base_tree",
    "reviewed_head",
    "reviewed_tree",
    "packet_sha256",
    "input_sha256",
)
REVIEW_ASSIGNMENT_FIELDS = {
    "task",
    "operation",
    "generation",
    "gate",
    "reviewer",
    "request_key",
    "input_sha256",
    "original_base_head",
    "original_base_tree",
    "reviewed_head",
    "reviewed_tree",
    "packet_sha256",
}
REVIEW_START_FIELDS = {
    "source",
    "assignment_sha256",
    "request_key",
    "reviewer",
    "placement_id",
    "input_id",
    "input_sha256",
    "turn_id",
    "send_response_sha256",
    "turn_readback_sha256",
}
REVIEW_RETURN_FIELDS = {
    "source",
    "association_sha256",
    "reviewer",
    "input_id",
    "turn_id",
    "message_id",
    "return_readback_sha256",
    "result_sha256",
    "result",
}


class DirectReview(NamedTuple):
    """The current local obligation and its independently verified handoff."""

    pointer: str | None
    record: dict[str, object]
    phase: str
    handoff: dict[str, object] | None = None
    receipt: str | None = None


class ReadUnavailable(ValueError):
    """Report a stable reason for an unavailable membership read."""


def mapping(value: object) -> dict[str, object]:
    """Require a JSON object before accessing its contents."""
    if not isinstance(value, dict):
        raise ValueError("expected a JSON object")
    return cast(dict[str, object], value)


def text(value: object, limit: int = 1500) -> str:
    """Validate a bounded, nonempty public summary or reference."""
    if not isinstance(value, str) or not value.strip() or len(value) > limit:
        raise ValueError("invalid or oversized text")
    if any(ord(char) < 32 and char not in "\n\t" for char in value):
        raise ValueError("control characters are forbidden")
    return value


def native(value: object) -> str:
    """Require an exact canonical native agent UUID."""
    result = text(value, 36)
    if str(uuid.UUID(result)) != result:
        raise ValueError("native/session identity must be a canonical UUID")
    return result


def session_identity(value: object) -> str:
    """Accept a canonical UUID or exact Paseo provider session ID."""
    result = text(value, 132)
    if PROVIDER_SESSION.fullmatch(result):
        return result
    return native(result)


def identity(owner: object, session: object) -> dict[str, object]:
    """Construct the procedural owner binding, not native attestation."""
    return {"native_id": native(owner), "session_id": session_identity(session)}


def digest(value: bytes) -> str:
    """Hash exact bytes for bindings and immutable checkpoint history."""
    return hashlib.sha256(value).hexdigest()


def encoded(value: object, limit: int = MAX_BYTES) -> bytes:
    """Encode a bounded canonical JSON document without nonfinite values."""
    result = (
        json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n"
    ).encode()
    if len(result) > limit:
        raise ValueError("checkpoint exceeds size limit")
    return result


def unique_pairs(pairs: list[tuple[str, object]]) -> dict[str, object]:
    """Reject duplicate JSON keys rather than silently choosing one."""
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def parsed(raw: bytes, limit: int = MAX_BYTES) -> dict[str, object]:
    """Read strict JSON with bounded size and no nonfinite constants."""
    if len(raw) > limit:
        raise ValueError("document exceeds size limit")
    return mapping(json.loads(raw, object_pairs_hook=unique_pairs, parse_constant=reject_constant))


def reject_constant(value: str) -> object:
    """Reject JSON extensions such as NaN and Infinity."""
    raise ValueError(f"nonfinite JSON constant: {value}")


def bounded_file(path: str, limit: int = MAX_BYTES) -> bytes:
    """Read a bounded regular input without blocking on a FIFO or device."""
    if not Path(path).is_absolute():
        raise ValueError("input paths must be absolute")
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError("input must be a regular file")
        with os.fdopen(fd, "rb", closefd=False) as source:
            result = source.read(limit + 1)
    finally:
        os.close(fd)
    if len(result) > limit:
        raise ValueError("input exceeds size limit")
    return result


def source_bindings(plan: str, profile: str) -> dict[str, object]:
    """Bind finite source artifacts and reject governed plan selections."""
    bindings: dict[str, object] = {}
    for kind, path in (("plan", plan), ("profile", profile)):
        raw = bounded_file(path, MAX_SOURCE_BYTES)
        if kind == "plan":
            markers = re.findall(
                r"(?im)^[ \t]*(?:\*\*orchestration:\*\*|orchestration:)[ \t]*([^\r\n]*)",
                raw.decode("utf-8"),
            )
            if not markers or not {m.strip() for m in markers} <= PASEO_SURFACE_VALUES:
                raise ValueError("plan must select Paseo-direct only")
        bindings[kind] = path
        bindings[kind + "_sha256"] = digest(raw)
    return bindings


def validate_data(value: object) -> dict[str, object]:
    """Accept public progress summaries only, with fixed bounded fields."""
    data = mapping(value)
    if set(data) - DATA_KEYS:
        raise ValueError("unsupported checkpoint data field")
    for key in ("summary", "heartbeat_id", "liveness_id"):
        if key in data:
            text(data[key], 4000 if key == "summary" else 200)
    for key, limit in (
        ("active_work", 6),
        ("next_actions", 3),
        ("artifact_refs", 12),
        ("blockers", 12),
    ):
        items = data.get(key, [])
        if not isinstance(items, list) or len(items) > limit:
            raise ValueError(f"invalid {key} list")
        for item in items:
            if key != "blockers":
                text(item)
                continue
            blocker = mapping(item)
            required = {"owner", "evidence", "next_action", "resumption_trigger"}
            if not required <= set(blocker) <= required | BLOCKER_OPTIONAL:
                raise ValueError("blocker must include owner and trigger")
            for field in required:
                text(blocker[field])
            if "class" in blocker:
                if text(blocker["class"], 20) not in BLOCKER_CLASSES:
                    raise ValueError("unsupported blocker class")
            if "due_at" in blocker:
                utc_time(blocker["due_at"])
            if "rung" in blocker:
                rung = blocker["rung"]
                if type(rung) is not int or not 0 <= rung <= 3:
                    raise ValueError("invalid blocker rung")
            if "artifact" in blocker:
                text(blocker["artifact"], 300)
            if "key" in blocker:
                text(blocker["key"], 120)
    for registration in validate_registrations(data.get("wake_registrations", [])):
        legacy_id = data.get(str(registration["kind"]) + "_id")
        if legacy_id is not None and legacy_id != registration["id"]:
            raise ValueError("wake registration contradicts its bound id")
    if len(encoded(data)) > 16384:
        raise ValueError("progress summary exceeds size limit")
    return data


def utc_time(value: object) -> dt.datetime:
    """Require a finite UTC registration timestamp with explicit seconds."""
    raw = text(value, 40)
    pattern = (
        r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}"
        r"(?:\.\d{1,6})?(?:Z|\+00:00)"
    )
    if re.fullmatch(pattern, raw) is None:
        raise ValueError("registration timestamp must be explicit UTC")
    return dt.datetime.fromisoformat(raw.replace("Z", "+00:00"))


def blocker_key(blocker: dict[str, object]) -> str:
    """Return the stable identity: explicit key, else normalized owner."""
    explicit = blocker.get("key")
    if explicit is not None:
        return str(explicit)
    return re.sub(r"\s+", " ", str(blocker.get("owner", "")).strip())


def blocker_keys(blockers: list[object]) -> list[str]:
    """Disambiguate duplicate identities in list order, never by text."""
    seen: dict[str, int] = {}
    result: list[str] = []
    for item in blockers:
        base = blocker_key(mapping(item))
        ordinal = seen.get(base, 0)
        seen[base] = ordinal + 1
        result.append(base if ordinal == 0 else f"{base}#{ordinal}")
    return result


def enforce_due(submitted: list[object], previous: list[object]) -> None:
    """Require a fresh artifact when either explicit deadline has passed."""
    now = dt.datetime.now(dt.timezone.utc)
    prior = dict(zip(blocker_keys(previous), (mapping(item) for item in previous)))
    for key, item in zip(blocker_keys(submitted), submitted):
        old = prior.get(key)
        if old is None:
            continue
        blocker = mapping(item)
        deadlines = (old.get("due_at"), blocker.get("due_at"))
        if not any(due is not None and utc_time(due) < now for due in deadlines):
            continue
        artifact = cast(str, blocker.get("artifact", "")).strip()
        previous_artifact = cast(str, old.get("artifact", "")).strip()
        if not artifact or artifact == previous_artifact:
            raise ValueError(f"overdue blocker {key!r} cannot be carried without a new artifact")


def blocker_run_starts(
    root: int, state: dict[str, object], keys: list[str]
) -> dict[str, dt.datetime]:
    """Find proven starts on the committed ancestry of the validated state."""
    counts = Counter(keys)
    unresolved = {key for key, count in counts.items() if count == 1}
    starts: dict[str, dt.datetime] = {}
    child = state
    child_time = dt.datetime.fromisoformat(str(child["updated_at"]))
    for _ in range(MAX_BLOCKER_PARENTS):
        if not unresolved:
            break
        parent_hash = child["parent_digest"]
        if parent_hash is None:
            if child["revision"] == 0:
                starts.update(dict.fromkeys(unresolved, child_time))
            break
        try:
            pointer = hash_text(parent_hash)
            raw = read_at(root, f"history-{pointer}.json")
            if digest(raw) != pointer:
                break
            parent = validate_state(parsed(raw))
            parent_time = dt.datetime.fromisoformat(str(parent["updated_at"]))
            if (
                next_revision(parent) != child["revision"]
                or parent["epic"] != child["epic"]
                or parent["surface"] != child["surface"]
                or parent_time > child_time
            ):
                break
            items = cast(list[object], mapping(parent["data"]).get("blockers", []))
            parent_counts = Counter(blocker_keys(items))
        except (OSError, ValueError, TypeError, RecursionError):
            break
        for key in unresolved - parent_counts.keys():
            starts[key] = child_time
        unresolved = {key for key in unresolved if parent_counts[key] == 1}
        child, child_time = parent, parent_time
    return starts


def blocker_projection(
    root: int, state: dict[str, object], *, include_deadlines: bool = False
) -> tuple[list[str], int, float | None]:
    """Project blocker age and deadlines without treating missing history as youth."""
    blockers = cast(list[object], mapping(state["data"]).get("blockers", []))
    if not blockers:
        return [], 0, None
    snapshot = dt.datetime.now(dt.timezone.utc)
    keys = blocker_keys(blockers)
    starts = blocker_run_starts(root, state, keys)
    overdue = 0
    ages: list[float] = []
    lines: list[str] = []
    for key, item in zip(keys, blockers):
        blocker = mapping(item)
        start = starts.get(key)
        age = (
            (snapshot - start).total_seconds() / 3600
            if (start is not None and start <= snapshot)
            else None
        )
        if age is not None:
            ages.append(age)
        due = blocker.get("due_at")
        if due is not None:
            is_overdue = utc_time(due) < snapshot
        else:
            is_overdue = age >= 24 if age is not None else None
        overdue += is_overdue is True
        due_text = " OVERDUE" if is_overdue else " overdue unknown" if is_overdue is None else ""
        deadline = f" due {due}" if include_deadlines and due is not None else ""
        lines.append(
            f"{key[:48]} [{str(blocker.get('class', 'unclassified'))[:20]}]"
            f" age {'unknown' if age is None else f'{age:.1f}h'}{due_text}{deadline}"
            f" next {str(blocker.get('next_action', ''))[:60]}"
            f" trigger {str(blocker.get('resumption_trigger', ''))[:60]}"
        )
    oldest = max(ages) if len(ages) == len(blockers) else None
    return lines, overdue, oldest


def validate_registrations(value: object) -> list[dict[str, object]]:
    """Bound actual wake references without inventing scheduling authority."""
    if not isinstance(value, list) or len(value) > 2:
        raise ValueError("at most two wake registrations are supported")
    result: list[dict[str, object]] = []
    ids: set[str] = set()
    kinds: set[str] = set()
    required = {"id", "kind", "expires_at", "renew_at"}
    for item in value:
        registration = mapping(item)
        if not required <= set(registration) <= required | {"status"}:
            raise ValueError("invalid wake registration fields")
        reference = text(registration["id"], 200)
        if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.:-]*", reference) is None:
            raise ValueError("invalid wake registration id")
        kind = text(registration["kind"], 20)
        status = text(registration.get("status", "active"), 20)
        if kind not in {"heartbeat", "liveness"} or status not in {"active", "disabled"}:
            raise ValueError("unsupported wake kind or status")
        if reference in ids or kind in kinds:
            raise ValueError("duplicate wake registration id or kind")
        if utc_time(registration["renew_at"]) >= utc_time(registration["expires_at"]):
            raise ValueError("renew_at must precede expires_at")
        ids.add(reference)
        kinds.add(kind)
        result.append(registration)
    return result


def wake_maintenance(state: dict[str, object]) -> list[dict[str, object]]:
    """Report advisory deadlines without performing registration effects."""
    now = dt.datetime.now(dt.timezone.utc)
    data = mapping(state["data"])
    result: list[dict[str, object]] = []
    for registration in validate_registrations(data.get("wake_registrations", [])):
        status = registration.get("status", "active")
        action = "none"
        if status != "disabled":
            expires = utc_time(registration["expires_at"])
            renew = utc_time(registration["renew_at"])
            status = "expired" if now >= expires else "renew_due" if now >= renew else "current"
            if state["status"] in CLOSED:
                action = "confirm_shutdown"
            elif status in {"expired", "renew_due"}:
                action = "owner_renewal_review"
        result.append(
            {
                "id": registration["id"],
                "kind": registration["kind"],
                "status": status,
                "renew_at": registration["renew_at"],
                "expires_at": registration["expires_at"],
                "advisory_action": action,
            }
        )
    return result


def validate_retired_events(value: object) -> set[str]:
    """Validate a bounded set of exact IDs whose replay must be refused."""
    if not isinstance(value, list) or len(value) > MAX_RETIRED_EVENTS:
        raise ValueError("invalid retired event list")
    retired = {text(event_id, 200) for event_id in value}
    if len(retired) != len(value):
        raise ValueError("duplicate retired event id")
    return retired


def validate_journal(value: object) -> dict[str, object]:
    """Require an exact, versioned index reference in the checkpoint."""
    try:
        journal = mapping(value)
        version = journal.get("schema_version")
        if type(version) is not int or version != 1:
            raise ReadUnavailable("unsupported_journal")
        if journal.keys() != {
            "schema_version",
            "root_sha256",
            "origin_sha256",
            "legacy_archive_sha256",
        }:
            raise ValueError("invalid journal fields")
        hash_text(journal["root_sha256"])
        hash_text(journal["origin_sha256"])
        if journal["legacy_archive_sha256"] is not None:
            hash_text(journal["legacy_archive_sha256"])
        return journal
    except ReadUnavailable:
        raise
    except ValueError as error:
        raise ReadUnavailable("journal_corrupt") from error


def tracker_key(value: object) -> str:
    """Require a full tracker key. The project entry point checks the configured prefix."""
    key = text(value, 40)
    if re.fullmatch(r"[A-Z][A-Z0-9]*-[1-9][0-9]*", key) is None:
        raise ValueError("expected a confirmed tracker key")
    return key


def validate_state(value: object) -> dict[str, object]:
    """Fail closed on malformed state, bindings, revisions or event records."""
    state = mapping(value)
    if (
        not STATE_KEYS <= state.keys() <= (STATE_KEYS | OPTIONAL_STATE_KEYS)
        or type(state["schema_version"]) is not int
        or state["schema_version"] != 1
    ):
        raise ValueError("unsupported checkpoint schema")
    if state["surface"] not in PASEO_SURFACE_VALUES:
        raise ValueError("governed checkpoints belong to Kontor")
    tracker_key(state["epic"])
    owner = mapping(state["owner"])
    if owner != identity(owner.get("native_id"), owner.get("session_id")):
        raise ValueError("invalid owner binding")
    revision = state["revision"]
    if type(revision) is not int or revision < 0:
        raise ValueError("invalid revision")
    if state["status"] not in STATUSES:
        raise ValueError("invalid status")
    bindings = mapping(state["bindings"])
    if set(bindings) != {"plan", "plan_sha256", "profile", "profile_sha256"}:
        raise ValueError("invalid bindings")
    for kind in ("plan", "profile"):
        if not Path(text(bindings[kind], 4096)).is_absolute():
            raise ValueError("binding path must be absolute")
        hash_text(bindings[kind + "_sha256"])
    if state["parent_digest"] is not None:
        hash_text(state["parent_digest"])
    if REVIEW_LINK in state:
        hash_text(state[REVIEW_LINK])
    if OWNER_CUTOVER in state and (
        type(state[OWNER_CUTOVER]) is not int or state[OWNER_CUTOVER] != OWNER_CUTOVER_VERSION
    ):
        raise ValueError("unsupported checkpoint schema")
    if dt.datetime.fromisoformat(text(state["updated_at"], 40)).tzinfo is None:
        raise ValueError("checkpoint timestamp requires a timezone")
    if state["authority_reference"] is not None:
        text(state["authority_reference"])
    events = mapping(state["events"])
    if len(events) > MAX_EVENTS:
        raise ValueError("event journal is full")
    for event_id, request_hash in events.items():
        text(event_id, 200)
        hash_text(request_hash)
    if validate_retired_events(state.get("retired_events", [])) & events.keys():
        raise ValueError("retired and active event ids overlap")
    if "journal" in state:
        if "retired_events" in state:
            raise ReadUnavailable("journal_corrupt")
        validate_journal(state["journal"])
    validate_data(state["data"])
    return state


def hash_text(value: object) -> str:
    """Require a lowercase SHA-256 digest."""
    result = text(value, 64)
    if re.fullmatch(r"[0-9a-f]{64}", result) is None:
        raise ValueError("invalid SHA-256")
    return result


def directory(path: str, create: bool = False) -> int:
    """Walk physical directories through file descriptors without symlinks."""
    parts = Path(path).parts
    if not Path(path).is_absolute() or ".." in parts or len(parts) < 2:
        raise ValueError("state must be a physical absolute directory")
    current = os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    try:
        for index, name in enumerate(parts[1:]):
            if create and index == len(parts) - 2:
                try:
                    os.mkdir(name, 0o700, dir_fd=current)
                except FileExistsError:
                    pass
            following = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=current)
            os.close(current)
            current = following
        info = os.fstat(current)
        if info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise ValueError("state directory must be owner-only")
        return current
    except BaseException:
        os.close(current)
        raise


def safe_file(fd: int) -> None:
    """Refuse foreign, linked, nonregular or exposed state files."""
    info = os.fstat(fd)
    if (
        not stat.S_ISREG(info.st_mode)
        or info.st_uid != os.getuid()
        or info.st_mode & 0o077
        or info.st_nlink != 1
    ):
        raise ValueError("state file must be private and unlinked")


@contextlib.contextmanager
def locked(path: str, create: bool = False) -> Iterator[int]:
    """Serialize compare-and-swap writers with a private flock file."""
    root = directory(path, create)
    lock = -1
    try:
        flags = os.O_RDWR | os.O_NOFOLLOW | (os.O_CREAT if create else 0)
        lock = os.open("writer.lock", flags, 0o600, dir_fd=root)
        safe_file(lock)
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield root
    finally:
        if lock >= 0:
            os.close(lock)
        os.close(root)


def read_at(root: int, name: str, limit: int = MAX_BYTES) -> bytes:
    """Read a bounded private file under the already checked state root."""
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=root)
    try:
        safe_file(fd)
        with os.fdopen(fd, "rb", closefd=False) as source:
            result = source.read(limit + 1)
        if len(result) > limit:
            raise ValueError("state file exceeds size limit")
        return result
    finally:
        os.close(fd)


def replace_private(root: int, name: str, raw: bytes) -> None:
    """Replace a private state file atomically and persist its directory entry."""
    temporary = ".checkpoint-" + str(uuid.uuid4())
    try:
        new_file(root, temporary, raw)
        os.replace(temporary, name, src_dir_fd=root, dst_dir_fd=root)
        os.fsync(root)
    finally:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(temporary, dir_fd=root)


def _has_review_marker(root: int) -> bool:
    """Check the exact activation marker when present."""
    try:
        marker = read_at(root, REVIEW_ENABLED, len(REVIEW_MARKER))
    except FileNotFoundError:
        return False
    if marker != REVIEW_MARKER:
        raise ValueError("direct review activation marker changed")
    return True


def review_head(root: int) -> dict[str, object] | None:
    """Read the publication head without inferring checkpoint enrollment."""
    try:
        raw = read_at(root, REVIEW_HEAD, MAX_REVIEW_HEAD_BYTES)
    except FileNotFoundError:
        if _has_review_marker(root):
            raise ValueError("direct review head is missing") from None
        return None
    head = parsed(raw, MAX_REVIEW_HEAD_BYTES)
    fields = {"checkpoint", "review", "pending_parent"}
    if head.keys() not in (fields, fields | {"first_binding"}):
        raise ValueError("direct review head is malformed")
    hash_text(head["checkpoint"])
    hash_text(head["review"])
    if "first_binding" in head:
        intent = mapping(head["first_binding"])
        if (
            head["pending_parent"] is None
            or intent.keys() != {"event_id", "record"}
            or encoded(head, MAX_REVIEW_HEAD_BYTES) != raw
        ):
            raise ValueError("direct review first-binding intent is malformed")
        text(intent["event_id"], 200)
        mapping(intent["record"])
    if head["pending_parent"] is not None:
        hash_text(head["pending_parent"])
    elif not _has_review_marker(root):
        raise ValueError("direct review activation marker is missing")
    return head


def finish_review_publish(root: int, head: dict[str, object]) -> None:
    """Finish a staged local publication under the checkpoint writer lock."""
    immutable_file(root, REVIEW_ENABLED, REVIEW_MARKER, len(REVIEW_MARKER))
    replace_private(root, REVIEW_HEAD, encoded({**head, "pending_parent": None}))


def _read_checkpoint_history(root: int) -> tuple[dict[str, object], str]:
    """Require the checkpoint to match its immutable history snapshot."""
    raw = read_at(root, "checkpoint.json")
    state_hash = digest(raw)
    state = validate_state(parsed(raw))
    if read_at(root, "history-" + state_hash + ".json") != raw:
        raise ValueError("checkpoint history mismatch")
    return state, state_hash


def _pinned_review_record(root: int, state: dict[str, object]) -> dict[str, object]:
    """Read the exact record named by the checkpoint itself."""
    pointer = hash_text(state[REVIEW_LINK])
    record = review_object(root, "record", pointer)
    if record.keys() not in (REVIEW_RECORD_FIELDS, REVIEW_RECORD_FIELDS | {SUPERSESSION}):
        raise ValueError("direct review record fields are incomplete")
    if record["previous"] is not None:
        hash_text(record["previous"])
    hash_text(record["claims"])
    require_review_owner(state, record)
    return record


def _refuse_detached_review_metadata(root: int, *, staged_record: str | None = None) -> None:
    """Refuse detached artifacts, except the single record named by an intent."""
    committed_prefixes = (
        "direct-review-record-",
        "direct-review-association-",
        "direct-review-evidence-",
        "direct-review-disposition-",
        "direct-review-supersession-",
    )
    with os.scandir(root) as entries:
        if any(
            entry.name != staged_record and entry.name.startswith(committed_prefixes)
            for entry in entries
        ):
            raise ValueError("direct review metadata has no checkpoint link")


def _check_review_checkpoint(
    root: int, state: dict[str, object], state_hash: str | None
) -> dict[str, object] | None:
    """Check finalized agreement or refuse detached review metadata."""
    head = review_head(root)
    if head is not None and head["pending_parent"] is not None:
        raise ValueError("direct review publication is pending")
    if REVIEW_LINK not in state:
        if head is not None:
            raise ValueError("direct review checkpoint has no record link")
        _refuse_detached_review_metadata(root)
        return None

    if head is None:
        raise ValueError("direct review head is missing")
    if state_hash != head["checkpoint"]:
        raise ValueError("direct review checkpoint rollback or conflict")
    if hash_text(state[REVIEW_LINK]) != head["review"]:
        raise ValueError("direct review checkpoint record link disagrees with head")
    return _pinned_review_record(root, state)


def current(root: int) -> tuple[dict[str, object], str]:
    """Read a consistent checkpoint without repairing a pending publication."""
    state, state_hash = _read_checkpoint_history(root)
    _check_review_checkpoint(root, state, state_hash)
    return state, state_hash


def _check_review_successor(
    parent: dict[str, object],
    parent_hash: str,
    successor: dict[str, object],
    record: dict[str, object],
) -> None:
    """Require a carried link or an exact successor of the parent's record."""
    previous = parent.get(REVIEW_LINK)
    if successor[REVIEW_LINK] == previous:
        return
    if record.get("previous") != previous:
        raise ValueError("direct review staged record predecessor changed")
    if previous is None:
        assignment = mapping(record.get("assignment"))
        if (
            parent["status"] != "active"
            or successor["status"] != "active"
            or assignment.get("checkpoint_sha256") != parent_hash
            or assignment.get("owner") != parent["owner"]
            or assignment.get("epic") != parent["epic"]
            or any(
                record.get(field) is not None
                for field in ("association", "receipt", "evidence", "disposition")
            )
        ):
            raise ValueError("direct review first binding does not match its parent")
        submitted = {
            key: value for key, value in assignment.items() if key in REVIEW_ASSIGNMENT_FIELDS
        }
        if assignment != bind_review(
            submitted, parent, parent_hash, DirectReview(None, {}, "none")
        ):
            raise ValueError("direct review first assignment changed")


def _first_binding_event(parent: dict[str, object], successor: dict[str, object]) -> str:
    """Find the single new event in a locally staged first binding."""
    added = mapping(successor["events"]).keys() - mapping(parent["events"]).keys()
    if len(added) != 1:
        raise ValueError("direct review first binding must add exactly one event")
    return text(added.pop(), 200)


def _verify_first_binding(
    root: int,
    head: dict[str, object],
    parent: dict[str, object],
    successor: dict[str, object],
    record: dict[str, object],
    event_id: str,
) -> bytes:
    """Verify the exact first settlement, including the original claims leaf."""
    parent_hash = hash_text(head["pending_parent"])
    pointer = hash_text(head["review"])
    if REVIEW_LINK in parent or record.keys() != REVIEW_RECORD_FIELDS:
        raise ValueError("direct review first-binding record is malformed")
    raw = encoded(record)
    if digest(raw) != pointer or successor.get(REVIEW_LINK) != pointer:
        raise ValueError("direct review first-binding record digest changed")
    _check_review_successor(parent, parent_hash, successor, record)

    parent_events = mapping(parent["events"])
    if (
        event_id in parent_events
        or event_id in validate_retired_events(parent.get("retired_events", []))
        or indexed_hash(root, parent, event_id) is not None
    ):
        raise ValueError("direct review first-binding event was already used")
    assignment = mapping(record["assignment"])
    submitted = {key: assignment[key] for key in REVIEW_ASSIGNMENT_FIELDS}
    request_hash = digest(encoded({"operation": "review-bind", "assignment": submitted}))
    expected = dict(
        parent,
        revision=next_revision(parent),
        parent_digest=parent_hash,
        updated_at=successor["updated_at"],
        events={**parent_events, event_id: request_hash},
    )
    expected[REVIEW_LINK] = pointer
    if successor != expected:
        raise ValueError("direct review first-binding checkpoint delta changed")

    claims = binding_review_claims(assignment)
    # A fresh index containing exactly these two claims is one root leaf.
    claim_bytes = encoded({"prefix": "", "events": claims}, MAX_JOURNAL_RECORD_BYTES)
    claim_root = hash_text(record["claims"])
    if claim_root != digest(claim_bytes):
        raise ValueError("direct review first-binding claims index changed")
    leaf, entries = journal_node(root, claim_root, "")
    if not leaf or entries != claims:
        raise ValueError("direct review first-binding claims do not match")
    return raw


def _materialize_first_binding(root: int, head: dict[str, object], raw: bytes) -> dict[str, object]:
    """Persist a validated first record, then retire the reconstruction intent."""
    name = f"direct-review-record-{head['review']}.json"
    _refuse_detached_review_metadata(root, staged_record=name)
    immutable_file(root, name, raw, MAX_BYTES)
    # The ordinary pending head may reach disk only after the record is durable.
    os.fsync(root)
    pending = {key: value for key, value in head.items() if key != "first_binding"}
    replace_private(root, REVIEW_HEAD, encoded(pending, MAX_REVIEW_HEAD_BYTES))
    return pending


def _check_review_recovery_custody(
    root: int,
    parent: dict[str, object],
    successor: dict[str, object],
    parent_record: dict[str, object],
) -> None:
    """Verify a staged transfer or resume against its existing event hash."""
    owner_changed = successor["owner"] != parent["owner"]
    if owner_changed:
        if parent["status"] == "completed" or successor["status"] != "transferred":
            raise ValueError("direct review staged transfer is invalid")
        operation = "transfer"
    elif parent["status"] in {"paused", "transferred"} and successor["status"] == "active":
        operation = "resume"
    elif successor["status"] == "transferred" and parent["status"] != "transferred":
        raise ValueError("direct review staged transfer requires a different successor")
    else:
        return

    if parent_record["disposition"] is None or successor[REVIEW_LINK] != parent[REVIEW_LINK]:
        raise ValueError(f"direct review staged {operation} requires an unchanged disposition")

    events = mapping(parent["events"])
    added = mapping(successor["events"]).keys() - events.keys()
    if len(added) != 1:
        raise ValueError(f"direct review staged {operation} must add exactly one event")
    event_id = text(added.pop(), 200)
    if (
        event_id in validate_retired_events(parent.get("retired_events", []))
        or indexed_hash(root, parent, event_id) is not None
    ):
        raise ValueError(f"direct review staged {operation} event was already used")

    authority = text(successor["authority_reference"])
    payload: dict[str, object] = {"operation": operation, "authority": authority}
    expected = dict(
        parent,
        revision=next_revision(parent),
        parent_digest=successor["parent_digest"],
        updated_at=successor["updated_at"],
        authority_reference=authority,
    )
    if operation == "transfer":
        payload["successor"] = successor["owner"]
        expected.update(owner=successor["owner"], status="transferred")
    else:
        expected["status"] = "active"
    expected["events"] = {**events, event_id: digest(encoded(payload))}
    if successor != expected:
        raise ValueError(f"direct review staged {operation} checkpoint delta changed")


def _recover_pending_review(root: int, *, owner: object, session: object) -> None:
    """Recover under writer.lock using the verified checkpoint owner."""
    head = review_head(root)
    if head is None or head["pending_parent"] is None:
        return

    pending = hash_text(head["pending_parent"])
    target = hash_text(head["checkpoint"])
    durable, present = _read_checkpoint_history(root)
    if present not in {pending, target}:
        raise ValueError("direct review checkpoint rollback or conflict")

    parent_raw = read_at(root, f"history-{pending}.json")
    staged = read_at(root, f"history-{target}.json")
    if digest(parent_raw) != pending or digest(staged) != target:
        raise ValueError("direct review staged history digest changed")
    parent = validate_state(parsed(parent_raw))
    successor = validate_state(parsed(staged))
    if successor["parent_digest"] != pending or successor["revision"] != next_revision(parent):
        raise ValueError("direct review staged checkpoint changed")
    if successor.get(REVIEW_LINK) != head["review"]:
        raise ValueError("direct review staged checkpoint record link disagrees with head")
    if successor.get(OWNER_CUTOVER) != parent.get(OWNER_CUTOVER):
        raise ValueError("direct review staged checkpoint changed the owner cutover version")

    # First binding keeps its original parent owner across the commit point.
    # Later recovery follows the checkpoint that is actually durable.
    first_binding = REVIEW_LINK not in parent
    if first_binding:
        refusal = (
            "direct review first binding recovery requires the original active owner and session"
        )
        if parent["status"] != "active":
            raise ValueError(refusal)
        required_owner = parent["owner"]
    else:
        refusal = (
            "direct review pending publication recovery requires the current owner and session"
        )
        required_owner = durable["owner"]
    try:
        caller = identity(owner, session)
    except ValueError:
        raise ValueError(refusal) from None
    if caller != required_owner:
        raise ValueError(refusal)

    marker = _has_review_marker(root)
    if "first_binding" in head:
        if present != pending or REVIEW_LINK in parent or marker:
            raise ValueError("direct review first-binding intent requires its unactivated parent")
        if encoded(successor) != staged:
            raise ValueError("direct review first-binding checkpoint is not canonical")
        intent = mapping(head["first_binding"])
        record = mapping(intent["record"])
        raw = _verify_first_binding(
            root, head, parent, successor, record, text(intent["event_id"], 200)
        )
        head = _materialize_first_binding(root, head, raw)
    else:
        if REVIEW_LINK in parent:
            if not marker:
                raise ValueError("direct review activation marker is missing")
            parent_record = _pinned_review_record(root, parent)
            _check_review_recovery_custody(root, parent, successor, parent_record)
        elif marker and present == pending:
            raise ValueError(
                "direct review first activation marker precedes checkpoint replacement"
            )

        review = read_direct_review(root, successor)
        if REVIEW_LINK in parent:
            _check_review_successor(parent, pending, successor, review.record)
            if SUPERSESSION in parent_record and successor[REVIEW_LINK] != parent[REVIEW_LINK]:
                prior = read_direct_review(root, parent)
                no_pending_capture(root, prior.record)
                assignment = mapping(review.record["assignment"])
                submitted = {k: assignment.get(k) for k in REVIEW_ASSIGNMENT_FIELDS}
                if review.phase != "awaiting_association" or assignment != bind_review(
                    submitted, parent, pending, prior
                ):
                    raise ValueError("direct review staged replacement changed")
        else:
            if encoded(successor) != staged:
                raise ValueError("direct review first-binding checkpoint is not canonical")
            _verify_first_binding(
                root,
                head,
                parent,
                successor,
                review.record,
                _first_binding_event(parent, successor),
            )

    if present == pending:
        replace_private(root, "checkpoint.json", staged)
    finish_review_publish(root, head)


def new_file(root: int, name: str, raw: bytes) -> None:
    """Persist private immutable bytes with exclusive creation and fsync."""
    fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=root)
    try:
        with os.fdopen(fd, "wb", closefd=False) as target:
            target.write(raw)
            target.flush()
            os.fsync(fd)
    finally:
        os.close(fd)


def immutable_file(root: int, name: str, raw: bytes, limit: int) -> None:
    """Stage complete bytes before making their immutable name visible."""
    try:
        previous = read_at(root, name, limit)
    except FileNotFoundError:
        temporary = ".immutable-" + str(uuid.uuid4())
        try:
            new_file(root, temporary, raw)
            os.rename(temporary, name, src_dir_fd=root, dst_dir_fd=root)
        finally:
            with contextlib.suppress(FileNotFoundError):
                os.unlink(temporary, dir_fd=root)
    else:
        if previous != raw:
            raise ValueError("immutable file collision")


def journal_key(event_id: str) -> str:
    """Route the exact ID while leaving its full value in the leaf."""
    return digest(event_id.encode("utf-8", "surrogatepass"))


def journal_node(root: int, pointer: str, prefix: str) -> tuple[bool, dict[str, str]]:
    """Authenticate a bounded node and its local routing invariants."""
    try:
        raw = read_at(root, f"journal-{pointer}.json", MAX_JOURNAL_RECORD_BYTES)
        if digest(raw) != pointer:
            raise ValueError("journal node digest mismatch")
        node = parsed(raw, MAX_JOURNAL_RECORD_BYTES)
        if node.get("prefix") != prefix:
            raise ValueError("journal node prefix mismatch")
        if node.keys() == {"prefix", "events"}:
            events = mapping(node["events"])
            if len(events) > JOURNAL_BUCKET_SIZE or (prefix and not events):
                raise ValueError("invalid journal bucket size")
            for event_id, value in events.items():
                if not journal_key(text(event_id, 200)).startswith(prefix):
                    raise ValueError("journal event prefix mismatch")
                hash_text(value)
            return True, cast(dict[str, str], events)
        if node.keys() == {"prefix", "children"} and len(prefix) < 64:
            children = mapping(node["children"])
            if children and all(len(key) == 1 and key in HEX for key in children):
                for value in children.values():
                    hash_text(value)
                return False, cast(dict[str, str], children)
        raise ValueError("invalid journal node")
    except FileNotFoundError as error:
        raise ReadUnavailable("journal_missing") from error
    except (OSError, ValueError, TypeError, RecursionError) as error:
        raise ReadUnavailable("journal_corrupt") from error


def journal_lookup(root: int, pointer: str, event_id: str) -> str | None:
    """Prove membership or absence along one authenticated trie path."""
    key = journal_key(event_id)
    prefix = ""
    while True:
        leaf, entries = journal_node(root, pointer, prefix)
        if leaf:
            return entries.get(event_id)
        digit = key[len(prefix)]
        if digit not in entries:
            return None
        pointer = entries[digit]
        prefix += digit


def journal_insert(root: int, pointer: str | None, prefix: str, added: dict[str, str]) -> str:
    """Persist a batch by replacing only the affected immutable paths."""
    leaf, entries = journal_node(root, pointer, prefix) if pointer else (True, {})
    if leaf:
        if entries.keys() & added.keys():
            raise ReadUnavailable("journal_corrupt")
        added = entries | added
        if len(added) <= JOURNAL_BUCKET_SIZE:
            return write_journal_node(root, {"prefix": prefix, "events": added})
        entries = {}
    if len(prefix) == 64:
        raise ValueError("journal hash bucket exhausted")
    groups: dict[str, dict[str, str]] = {}
    for event_id, value in added.items():
        digit = journal_key(event_id)[len(prefix)]
        groups.setdefault(digit, {})[event_id] = value
    for digit, group in groups.items():
        entries[digit] = journal_insert(root, entries.get(digit), prefix + digit, group)
    return write_journal_node(root, {"prefix": prefix, "children": entries})


def write_journal_node(root: int, value: dict[str, object]) -> str:
    """Publish one immutable, content-addressed index record."""
    raw = encoded(value, MAX_JOURNAL_RECORD_BYTES)
    pointer = digest(raw)
    immutable_file(root, f"journal-{pointer}.json", raw, MAX_JOURNAL_RECORD_BYTES)
    return pointer


def indexed_hash(root: int, state: dict[str, object], event_id: str) -> str | None:
    """Check one ID against the external authority, when configured."""
    if "journal" not in state:
        return None
    journal = mapping(state["journal"])
    result = journal_lookup(root, str(journal["root_sha256"]), event_id)
    if result is not None and event_id in mapping(state["events"]):
        raise ReadUnavailable("journal_corrupt")
    return result


def _publish(
    root: int, state: dict[str, object], *, review_record: dict[str, object] | None = None
) -> dict[str, object]:
    """Publish immutable history and pin the exact review record in the checkpoint."""
    parent_value = state["parent_digest"]
    parent_hash = hash_text(parent_value) if parent_value is not None else None
    previous: dict[str, object] = {}
    if parent_hash is not None:
        previous_raw = read_at(root, "checkpoint.json", MAX_SOURCE_BYTES)
        if digest(previous_raw) != parent_hash:
            raise ValueError("checkpoint publication parent changed")
        previous = parsed(previous_raw, MAX_SOURCE_BYTES)
    previous_record = _check_review_checkpoint(root, previous, parent_hash)
    if state.get(REVIEW_LINK) != previous.get(REVIEW_LINK):
        raise ValueError("direct review publication changed the inherited record link")
    if (OWNER_CUTOVER in state) != (OWNER_CUTOVER in previous) or state.get(
        OWNER_CUTOVER
    ) != previous.get(OWNER_CUTOVER):
        raise ValueError("checkpoint publication changed the owner cutover version")

    record_raw = None
    if review_record is not None:
        if parent_hash is None:
            raise ValueError("direct review publication requires a checkpoint parent")
        record_raw = encoded(review_record)
        state[REVIEW_LINK] = digest(record_raw)
        _check_review_successor(previous, parent_hash, state, review_record)
        require_review_owner(state, review_record)
    elif previous_record is not None:
        require_review_owner(state, previous_record)

    raw = encoded(validate_state(state))
    state_hash = digest(raw)
    pointer = state.get(REVIEW_LINK)
    pending = (
        {"checkpoint": state_hash, "review": pointer, "pending_parent": hash_text(parent_hash)}
        if pointer is not None
        else None
    )
    intent = None
    if review_record is not None and previous_record is None:
        if pending is None or parent_hash is None:
            raise ValueError("direct review first binding requires a checkpoint parent")
        if read_at(root, f"history-{parent_hash}.json") != previous_raw:
            raise ValueError("checkpoint history mismatch")
        event_id = _first_binding_event(previous, state)
        record_raw = _verify_first_binding(root, pending, previous, state, review_record, event_id)
        intent = {
            **pending,
            "first_binding": {
                "event_id": event_id,
                "record": review_record,
            },
        }
        intent_raw = encoded(intent, MAX_REVIEW_HEAD_BYTES)
    elif record_raw is not None:
        immutable_file(root, f"direct-review-record-{pointer}.json", record_raw, MAX_BYTES)

    immutable_file(root, f"history-{state_hash}.json", raw, MAX_BYTES)
    # The claims and target history must be durable before exposing the intent.
    os.fsync(root)
    if intent is not None:
        replace_private(root, REVIEW_HEAD, intent_raw)
        pending = _materialize_first_binding(root, intent, cast(bytes, record_raw))
    elif pending is not None:
        replace_private(root, REVIEW_HEAD, encoded(pending, MAX_REVIEW_HEAD_BYTES))
    # The checkpoint replacement commits the local transition.
    replace_private(root, "checkpoint.json", raw)
    if pending is not None:
        finish_review_publish(root, pending)
    return {"ok": True, "duplicate": False, "digest": state_hash, "checkpoint": state}


def commit(root: int, state: dict[str, object]) -> dict[str, object]:
    """Publish an explicit migration without losing the event replay fence."""
    validate_state(state)
    previous_raw = read_at(root, "checkpoint.json", MAX_SOURCE_BYTES)
    parent = digest(previous_raw)
    if state["parent_digest"] != parent:
        raise ValueError("migration parent is not the current checkpoint")
    if read_at(root, f"history-{parent}.json", MAX_SOURCE_BYTES) != previous_raw:
        raise ValueError("checkpoint history mismatch")

    oversized_legacy = len(previous_raw) > MAX_BYTES
    if oversized_legacy:
        # The custodian binds and archives opaque legacy payloads separately.
        previous = parsed(previous_raw, MAX_SOURCE_BYTES)
        if "retired_events" in previous:
            raise ValueError("migrated checkpoint exceeds size limit")
    else:
        previous = validate_state(parsed(previous_raw))
    if "journal" in previous or "journal" in state:
        raise ValueError("journal changes require the qualified migration API")
    if state["revision"] != next_revision(previous):
        raise ValueError("migration revision must advance by one")
    previous_events = mapping(previous["events"])
    events = mapping(state["events"])
    retired = validate_retired_events(state.get("retired_events", []))
    previously_retired = validate_retired_events(previous.get("retired_events", []))
    removed = previous_events.keys() - events.keys()
    if not (previously_retired | removed) <= retired:
        raise ValueError("migration must preserve retired event ids")
    if not oversized_legacy and any(
        previous_events[event_id] != events[event_id]
        for event_id in previous_events.keys() & events
    ):
        raise ValueError("migration must preserve retained event hashes")
    return _publish(root, state)


def next_revision(state: dict[str, object]) -> int:
    """Advance an exact integer revision, including at the legacy anchor."""
    revision = state.get("revision")
    if type(revision) is not int or revision < 0:
        raise ValueError("invalid revision")
    return revision + 1


def migration_current(
    root: int, expected_revision: int, expected_digest: str
) -> tuple[dict[str, object], str]:
    """Bind a migration to the exact checkpoint approved by its caller."""
    state, parent = current(root)
    if (
        type(expected_revision) is not int
        or expected_revision != state["revision"]
        or hash_text(expected_digest) != parent
    ):
        raise ValueError("stale migration checkpoint")
    return state, parent


def legacy_event_hashes(
    state: dict[str, object], state_hash: str, proof: tuple[str, str] | None
) -> dict[str, str]:
    """Verify the custodian's archive against its exact oversized anchor."""
    if proof is None:
        raise ValueError("qualified legacy event archive is required")
    archive_path, archive_hash = proof
    raw = bounded_file(archive_path, MAX_SOURCE_BYTES)
    if digest(raw) != hash_text(archive_hash):
        raise ValueError("legacy event archive digest mismatch")
    archive = parsed(raw, MAX_SOURCE_BYTES)
    events = mapping(state["events"])
    rows = archive.get("events")
    if (
        archive.get("schema_version") != 1
        or archive.get("source_digest") != state_hash
        or archive.get("source_revision") != state["revision"]
        or not isinstance(rows, list)
        or archive.get("count") != len(rows)
        or len(rows) != len(events)
    ):
        raise ValueError("legacy event archive does not bind the anchor")
    hashes: dict[str, str] = {}
    for item in rows:
        row = mapping(item)
        event_id = text(row.get("id"), 200)
        if event_id not in events or event_id in hashes or "payload" not in row:
            raise ValueError("legacy event archive has unexpected ids")
        original = encoded(events[event_id], MAX_SOURCE_BYTES)
        recorded = hash_text(row.get("payload_sha256"))
        if (
            encoded(row["payload"], MAX_SOURCE_BYTES) != original
            or digest(original) != recorded
            or row.get("payload_bytes") != len(original)
        ):
            raise ValueError("legacy event archive payload mismatch")
        hashes[event_id] = recorded
    return hashes


def remember_hashes(hashes: dict[str, str], covered: set[str], previous: dict[str, object]) -> None:
    """Require exact ID coverage and stable payload hashes along lineage."""
    if previous.keys() - covered:
        raise ValueError("historical event ids are absent from coverage")
    for event_id, value in previous.items():
        request_hash = hash_text(value)
        if hashes.setdefault(event_id, request_hash) != request_hash:
            raise ValueError("historical event hash mismatch")


def migration_hashes(
    root: int, state: dict[str, object], legacy_archive: tuple[str, str] | None
) -> dict[str, str]:
    """Recover retired attribution once from the committed parent chain."""
    hashes = cast(dict[str, str], mapping(state["events"])).copy()
    covered = set(hashes) | validate_retired_events(state.get("retired_events", []))
    ancestor = state
    while ancestor["parent_digest"] is not None:
        pointer = hash_text(ancestor["parent_digest"])
        raw = read_at(root, f"history-{pointer}.json", MAX_SOURCE_BYTES)
        if digest(raw) != pointer:
            raise ValueError("migration history digest mismatch")
        previous = parsed(raw, MAX_SOURCE_BYTES)
        if (
            previous.get("epic") != state["epic"]
            or previous.get("surface") != state["surface"]
            or next_revision(previous) != ancestor["revision"]
            or "journal" in previous
        ):
            raise ValueError("invalid inline migration history")
        if len(raw) > MAX_BYTES:
            remember_hashes(
                hashes, covered, dict(legacy_event_hashes(previous, pointer, legacy_archive))
            )
            legacy_archive = None
            break
        validate_state(previous)
        retired = validate_retired_events(previous.get("retired_events", []))
        if retired - covered:
            raise ValueError("historical retired ids are absent from coverage")
        remember_hashes(hashes, covered, mapping(previous["events"]))
        ancestor = previous
    else:
        if ancestor["revision"] != 0 or ancestor["events"] or ancestor.get("retired_events"):
            raise ValueError("migration history does not reach inline genesis")
    if legacy_archive is not None or hashes.keys() != covered:
        raise ValueError("migration attribution does not cover every used id")
    return hashes


def publish_rollover(
    root: int, state: dict[str, object], parent: str, journal: dict[str, object]
) -> dict[str, object]:
    """Publish the new journal root and retire the active window together."""
    state.pop("retired_events", None)
    state.update(
        journal=journal,
        events={},
        revision=next_revision(state),
        parent_digest=parent,
        updated_at=timestamp(),
    )
    return _publish(root, state)


def migrate_journal(
    root: int,
    expected_revision: int,
    expected_digest: str,
    *,
    legacy_archive: tuple[str, str] | None = None,
) -> dict[str, object]:
    """Qualify an inline checkpoint under the caller's writer lock."""
    state, parent = migration_current(root, expected_revision, expected_digest)
    if "journal" in state:
        raise ValueError("checkpoint already has a journal")
    hashes = migration_hashes(root, state, legacy_archive)
    journal = {
        "schema_version": 1,
        "origin_sha256": parent,
        "root_sha256": journal_insert(root, None, "", hashes),
        "legacy_archive_sha256": legacy_archive[1] if legacy_archive else None,
    }
    return publish_rollover(root, state, parent, journal)


def rollover(root: int, expected_revision: int, expected_digest: str) -> dict[str, object]:
    """Index one active window under the caller's writer lock."""
    state, parent = migration_current(root, expected_revision, expected_digest)
    if "journal" not in state:
        raise ValueError("checkpoint requires a qualified journal migration")
    hashes = cast(dict[str, str], mapping(state["events"]))
    if not hashes:
        raise ValueError("checkpoint has no active events to roll over")
    journal = mapping(state["journal"]).copy()
    journal["root_sha256"] = journal_insert(root, str(journal["root_sha256"]), "", hashes)
    return publish_rollover(root, state, parent, journal)


def timestamp() -> str:
    """Produce a timezone-qualified checkpoint timestamp."""
    return dt.datetime.now(dt.timezone.utc).isoformat()


def request_bindings(args: argparse.Namespace) -> dict[str, object]:
    bindings = source_bindings(args.plan, args.profile)
    if getattr(args, "profile_sha256", bindings["profile_sha256"]) != bindings["profile_sha256"]:
        raise ValueError("Checkpoint profile changed before publication.")
    return bindings


def pending_initial(root: int) -> dict[str, object] | None:
    """Resolve the original write after a crash during the first publication."""
    try:
        os.stat("checkpoint.json", dir_fd=root, follow_symlinks=False)
    except FileNotFoundError:
        pass
    else:
        raise ValueError("checkpoint already exists")
    history = [name for name in os.listdir(root) if name.startswith("history-")]
    if not history:
        return None
    if len(history) != 1:
        raise ValueError("ambiguous initialization history")
    raw = read_at(root, history[0])
    state = validate_state(parsed(raw))
    if (
        history[0] != f"history-{digest(raw)}.json"
        or state["revision"] != 0
        or state["parent_digest"] is not None
        or encoded(state) != raw
    ):
        raise ValueError("not an initial checkpoint")
    return state


def initialize(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Initialize one explicit epic and owner without replacing old state."""
    if args.surface not in PASEO_SURFACE_VALUES:
        raise ValueError("this helper cannot govern a Kontor workflow")
    initial = pending_initial(root)
    bindings = request_bindings(args)
    desired = {
        "schema_version": 1,
        "epic": args.epic,
        "surface": PASEO_SURFACE,
        "owner": identity(args.owner, args.session),
        "bindings": bindings,
        "revision": 0,
        "status": "active",
        "updated_at": initial["updated_at"] if initial else timestamp(),
        "parent_digest": None,
        "events": {},
        "data": {},
        "authority_reference": args.authority,
    }
    if initial is not None and desired != initial:
        raise ValueError("a different owner initialization is pending")
    return _publish(root, desired)


def review_id(value: object) -> str:
    """Require an exact identifier without using it as a file name."""
    result = text(value, 200)
    if REVIEW_ID.fullmatch(result) is None:
        raise ValueError("direct review identifier is malformed")
    return result


class ReviewHeld(ValueError):
    """Give the bound owner the exact review holding a paused resume."""

    def __init__(self, review: DirectReview) -> None:
        super().__init__("direct review obligation must be resolved before resume")
        self.review = review_projection(review)


def read_review_capture(root: int, kind: str, binding: str, expected: str) -> dict[str, object]:
    """Read the exact private capture selected by an explicit owner settlement.

    The owner independently verifies native direct evidence, stages a private
    canonical JSON capture, and submits its digest under checkpoint CAS.
    The directory and owner checks are procedural custody. This helper
    verifies bytes and associations and has no native attestation capability.
    """
    name = f"direct-review-{kind}-{hash_text(binding)}.json"
    try:
        raw = read_at(root, name, MAX_SOURCE_BYTES)
    except FileNotFoundError:
        raise ValueError(f"direct review {kind} capture is missing") from None
    if digest(raw) != hash_text(expected):
        raise ValueError(f"direct review {kind} capture digest changed")
    capture = parsed(raw, MAX_SOURCE_BYTES)
    if encoded(capture, MAX_SOURCE_BYTES) != raw:
        raise ValueError(f"direct review {kind} capture is not canonical")
    return capture


def review_object(root: int, kind: str, pointer: str) -> dict[str, object]:
    """Read an immutable review record or complete handoff by exact digest."""
    pointer = hash_text(pointer)
    try:
        raw = read_at(root, f"direct-review-{kind}-{pointer}.json", MAX_SOURCE_BYTES)
    except FileNotFoundError:
        raise ValueError(f"direct review {kind} is missing") from None
    if digest(raw) != pointer:
        raise ValueError(f"direct review {kind} digest changed")
    return parsed(raw, MAX_SOURCE_BYTES)


def require_review_owner(state: dict[str, object], record: dict[str, object]) -> None:
    """Keep an outstanding review with its original procedural owner."""
    if record.get("disposition") is not None:
        return
    assignment = mapping(record.get("assignment"))
    if (
        assignment.get("owner") != state["owner"]
        or assignment.get("epic") != state["epic"]
        or state["status"] in {"completed", "transferred"}
    ):
        raise ValueError("direct review original owner or checkpoint changed")


def bind_review(
    submitted: dict[str, object], state: dict[str, object], parent: str, previous: DirectReview
) -> dict[str, object]:
    """Freeze the dispatch intent before Paseo assigns native input and turn IDs."""
    if submitted.keys() != REVIEW_ASSIGNMENT_FIELDS:
        raise ValueError("direct review assignment fields are incomplete")
    task = tracker_key(submitted["task"])
    if task.partition("-")[0] != tracker_key(state["epic"]).partition("-")[0]:
        raise ValueError("direct review requires a task in the same project")
    prior = mapping(previous.record.get("assignment", {}))
    generation = submitted["generation"]
    if type(generation) is not int or generation != cast(int, prior.get("generation", 0)) + 1:
        raise ValueError("direct review generation did not advance by one")
    if previous.phase == "superseded" and (
        prior["owner"] != state["owner"]
        or prior["epic"] != state["epic"]
        or any(submitted[k] != prior[k] for k in REPLACEMENT_PINS)
    ):
        raise ValueError("direct review replacement changed owner, gate or scope")
    reviewer = mapping(submitted["reviewer"])
    if (
        not {"native_id", "placement_id"}
        <= reviewer.keys()
        <= {"native_id", "placement_id", "session_id"}
    ):
        raise ValueError("direct review reviewer placement is incomplete")
    reviewer_id = native(reviewer["native_id"])
    review_id(reviewer["placement_id"])
    if reviewer.get("session_id") is not None:
        session_identity(reviewer["session_id"])
    if reviewer_id == mapping(state["owner"])["native_id"]:
        raise ValueError("direct review requires a different reviewer")
    for field in ("operation", "gate", "request_key"):
        review_id(submitted[field])
    for field in ("input_sha256", "packet_sha256"):
        hash_text(submitted[field])
    for field in ("original_base_head", "original_base_tree", "reviewed_head", "reviewed_tree"):
        oid = text(submitted[field], 64)
        if re.fullmatch(r"(?:[0-9a-f]{40}|[0-9a-f]{64})", oid) is None:
            raise ValueError("direct review requires full Git object IDs")
    return {
        **submitted,
        "epic": state["epic"],
        "owner": state["owner"],
        "checkpoint_sha256": parent,
    }


def verify_review_start(start: dict[str, object], assignment: dict[str, object]) -> None:
    """Correlate the separately observed send response and actual turn."""
    if start.keys() != REVIEW_START_FIELDS or start["source"] != "paseo-direct":
        raise ValueError("direct review start provenance is incomplete")
    reviewer = mapping(start["reviewer"])
    if reviewer != identity(reviewer.get("native_id"), reviewer.get("session_id")):
        raise ValueError("direct review actual reviewer identity is malformed")
    intended = mapping(assignment["reviewer"])
    known_session = intended.get("session_id")
    if (
        start["assignment_sha256"] != digest(encoded(assignment))
        or start["request_key"] != assignment["request_key"]
        or start["input_sha256"] != assignment["input_sha256"]
        or reviewer["native_id"] != intended["native_id"]
        or start["placement_id"] != intended["placement_id"]
        or (known_session is not None and reviewer["session_id"] != known_session)
    ):
        raise ValueError("direct review start does not match assignment")
    review_id(start["input_id"])
    review_id(start["turn_id"])
    sent = hash_text(start["send_response_sha256"])
    turn = hash_text(start["turn_readback_sha256"])
    if sent == turn:
        raise ValueError("direct review send and turn proofs must be distinct")


def verify_review_return(
    returned: dict[str, object], start: dict[str, object], association: str
) -> None:
    """Check the complete owner-captured return against the committed start."""
    if returned.keys() != REVIEW_RETURN_FIELDS or returned["source"] != "paseo-direct":
        raise ValueError("direct review return provenance is incomplete")
    message = review_id(returned["message_id"])
    if (
        returned["association_sha256"] != association
        or returned["reviewer"] != start["reviewer"]
        or returned["input_id"] != start["input_id"]
        or returned["turn_id"] != start["turn_id"]
        or message == start["input_id"]
    ):
        raise ValueError("direct review return does not match its association")
    proof = hash_text(returned["return_readback_sha256"])
    if proof in {start["send_response_sha256"], start["turn_readback_sha256"]}:
        raise ValueError("direct review return requires separate readback evidence")
    body = returned["result"]
    if not isinstance(body, str) or not body.strip():
        raise ValueError("direct review result is empty or malformed")
    if digest(body.encode("utf-8")) != hash_text(returned["result_sha256"]):
        raise ValueError("direct review full result digest changed")


def review_receipt(
    assignment: dict[str, object], association: str, evidence: str, returned: dict[str, object]
) -> str:
    """Bind the complete return evidence to exactly one assignment and start."""
    return digest(
        encoded(
            {
                "assignment_sha256": digest(encoded(assignment)),
                "association_sha256": association,
                "return_evidence_sha256": evidence,
                "message_id": returned["message_id"],
                "result_sha256": returned["result_sha256"],
            }
        )
    )


def review_claim(kind: str, scope: object, value: object) -> str:
    """Make a fixed-size replay key without conflating messages and turns."""
    return digest(encoded([kind, scope, value]))


def binding_review_claims(assignment: dict[str, object]) -> dict[str, str]:
    """Return the operation and logical request claims for a frozen assignment."""
    assignment_hash = digest(encoded(assignment))
    epic = assignment["epic"]
    return {
        review_claim("operation", epic, assignment["operation"]): assignment_hash,
        review_claim("request", epic, assignment["request_key"]): assignment_hash,
    }


def review_start_claims(start: dict[str, object]) -> tuple[str, str]:
    """Reserve the actual native input message and turn together."""
    return (
        review_claim("turn", start["reviewer"], start["turn_id"]),
        review_claim("message", start["reviewer"], start["input_id"]),
    )


def check_review_claims(root: int, index: str | None, claims: tuple[str, ...]) -> None:
    """Refuse ambiguous or previously used identities across dispositions."""
    if index is not None and any(
        journal_lookup(root, index, claim) is not None for claim in claims
    ):
        raise ValueError("direct review operation, turn or message was already bound")


def owner_cutover(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Fence old readers at a clean, exact active checkpoint under writer.lock."""
    state, parent = current(root)
    if state["owner"] != identity(args.owner, args.session):
        raise ValueError("foreign owner cannot modify this checkpoint")
    if args.expected_revision != state["revision"]:
        raise ValueError("stale expected revision")
    if hash_text(args.expected_digest) != parent:
        raise ValueError("stale expected digest")
    if OWNER_CUTOVER in state:
        raise ValueError("owner cutover already committed")
    if state["status"] != "active" or REVIEW_LINK in state:
        raise ValueError("owner cutover requires an active checkpoint before review binding")

    bindings = mapping(state["bindings"])
    if source_bindings(str(bindings["plan"]), str(bindings["profile"])) != bindings:
        raise ValueError("binding drift; authorized rebind required")

    successor = dict(
        state, revision=next_revision(state), parent_digest=parent, updated_at=timestamp()
    )
    successor[OWNER_CUTOVER] = OWNER_CUTOVER_VERSION
    raw = encoded(validate_state(successor))
    state_hash = digest(raw)
    immutable_file(root, f"history-{state_hash}.json", raw, MAX_BYTES)
    os.fsync(root)
    replace_private(root, "checkpoint.json", raw)
    return {"ok": True, "duplicate": False, "digest": state_hash, "checkpoint": successor}


def read_direct_review(root: int, state: dict[str, object]) -> DirectReview:
    """Project evidence from the record pinned by the validated checkpoint."""
    if REVIEW_LINK not in state:
        return DirectReview(None, {}, "none")

    pointer = hash_text(state[REVIEW_LINK])
    record = _pinned_review_record(root, state)
    assignment = mapping(record["assignment"])

    association = record["association"]
    phase = "awaiting_association"
    if association is not None:
        association = hash_text(association)
        start = review_object(root, "association", association)
        verify_review_start(start, assignment)
        phase = "waiting"
    if SUPERSESSION in record:
        review = DirectReview(pointer, record, "superseded")
        read_review_supersession(root, state, review, assignment["operation"])
        return review
    if record["receipt"] is None:
        if record["evidence"] is not None or record["disposition"] is not None:
            raise ValueError("direct review evidence or disposition has no receipt")
        return DirectReview(pointer, record, phase)

    if association is None:
        raise ValueError("direct review receipt has no committed association")
    receipt = hash_text(record["receipt"])
    evidence = hash_text(record["evidence"])
    returned = review_object(root, "evidence", evidence)
    verify_review_return(returned, start, association)
    if review_receipt(assignment, association, evidence, returned) != receipt:
        raise ValueError("direct review archived receipt does not match evidence")
    if record["disposition"] is not None:
        return DirectReview(pointer, record, "disposed", receipt=receipt)
    return DirectReview(pointer, record, "received", returned, receipt)


def review_projection(review: DirectReview, *, include_result: bool = False) -> dict[str, object]:
    """Render review state without copying the full result into prompts."""
    assignment = mapping(review.record["assignment"])
    result: dict[str, object] = {
        "phase": review.phase,
        "operation": assignment["operation"],
        "generation": assignment["generation"],
        "assignment_sha256": digest(encoded(assignment)),
    }
    if review.record["association"] is not None:
        result["association_sha256"] = review.record["association"]
    if review.receipt is not None:
        result["receipt_sha256"] = review.receipt
        result["return_evidence_sha256"] = review.record["evidence"]
    if review.phase == "superseded":
        result[SUPERSESSION] = review.record[SUPERSESSION]
    if review.phase == "disposed":
        result["disposition"] = review.record["disposition"]
    if include_result and review.handoff is not None:
        result["return"] = review.handoff
    return result


def read_review_disposition(
    root: int, state: dict[str, object], review: DirectReview, operation: object
) -> dict[str, object]:
    """Read a prior disposition through the current immutable claims index."""
    operation = review_id(operation)
    if not review.record:
        raise ValueError("direct review disposition is missing")
    key = review_claim("disposition", state["epic"], operation)
    pointer = journal_lookup(root, hash_text(review.record["claims"]), key)
    if pointer is None:
        raise ValueError("direct review disposition is missing")
    audit = review_object(root, "disposition", pointer)
    if (
        audit.get("owner") != state["owner"]
        or audit.get("epic") != state["epic"]
        or audit.get("operation") != operation
    ):
        raise ValueError("direct review disposition belongs to a different owner")
    return {"phase": "disposed", **audit}


def verify_reconciliation(record: dict[str, object], capture: dict[str, object]) -> None:
    """Validate custody and exact scope. Independent runtime verification belongs to the host."""
    if any(record[k] is not None for k in ("receipt", "evidence", "disposition")):
        raise ValueError("direct review with a return cannot be superseded")
    assignment = mapping(record["assignment"])
    evidence = hash_text(capture.get("evidence_sha256"))
    authority = hash_text(capture.get("authority_sha256"))
    subject = digest(encoded(assignment))
    expected = {k: assignment[k] for k in ("owner", "epic", "operation", "generation", "gate")}
    expected.update(
        source="paseo-direct",
        assignment_sha256=subject,
        association_sha256=record["association"],
        worker_state="reconciled-quiescent",
        authority_sha256=authority,
        evidence_sha256=evidence,
    )
    if type(capture.get("generation")) is not int or capture != expected:
        raise ValueError("direct review reconciliation changed owner, worker state or assignment")
    reserved = {
        subject,
        record["association"],
        "0" * 64,
        digest(b""),
        assignment["packet_sha256"],
        assignment["checkpoint_sha256"],
        assignment["input_sha256"],
        assignment["request_key"],
    }
    if evidence == authority or evidence in reserved or authority in reserved:
        raise ValueError("direct review requires distinct authority and worker evidence")


def no_pending_capture(root: int, record: dict[str, object]) -> None:
    """Do not bypass an uncommitted native association or a staged return."""
    association = record["association"]
    kind, key = (
        ("return", hash_text(association))
        if association is not None
        else ("start", digest(encoded(record["assignment"])))
    )
    try:
        os.stat(f"direct-review-{kind}-{key}.json", dir_fd=root, follow_symlinks=False)
    except FileNotFoundError:
        return
    raise ValueError("direct review pending capture requires reconciliation")


def read_review_supersession(
    root: int, state: dict[str, object], review: DirectReview, operation: object
) -> dict[str, object]:
    """Resolve the original owner audit independently of any later review or decision."""
    operation = review_id(operation)
    if not review.record:
        raise ValueError("direct review supersession is missing")
    index = hash_text(review.record["claims"])

    def claim(kind: str) -> str:
        value = journal_lookup(root, index, review_claim(kind, state["epic"], operation))
        if value is None:
            raise ValueError("direct review supersession is missing")
        return value

    pointer = claim("supersession")
    prior = claim("supersession-parent")
    record = review_object(root, "record", prior)
    audit = review_object(root, "supersession", pointer)
    if record.keys() != REVIEW_RECORD_FIELDS:
        raise ValueError("direct review supersession predecessor is invalid")
    verify_reconciliation(record, audit)
    if (
        audit["owner"] != state["owner"]
        or audit["epic"] != state["epic"]
        or audit["operation"] != operation
        or audit["assignment_sha256"] != claim("operation")
    ):
        raise ValueError("direct review supersession belongs to a different owner or operation")
    key = review_claim("quiescence", state["epic"], audit["evidence_sha256"])
    if journal_lookup(root, index, key) != pointer:
        raise ValueError("direct review supersession evidence claim changed")
    if record["association"] is not None:
        start = review_object(root, "association", hash_text(record["association"]))
        verify_review_start(start, mapping(record["assignment"]))
    if (
        SUPERSESSION in review.record
        and mapping(review.record["assignment"])["operation"] == operation
    ):
        expected = dict(record, previous=prior, claims=index, supersession_sha256=pointer)
        if review.record != expected:
            raise ValueError("direct review supersession changed its predecessor")
    return {"phase": "superseded", SUPERSESSION: pointer, **audit}


def supersede_review(
    root: int, state: dict[str, object], review: DirectReview, pointer: str
) -> dict[str, object]:
    """Keep the gate held. A trusted owner has reconciled the worker without a verdict."""
    if review.phase not in {"awaiting_association", "waiting"}:
        raise ValueError("direct review supersession requires an unanswered assignment")
    record = review.record
    assignment = mapping(record["assignment"])
    audit = read_review_capture(root, "reconciliation", digest(encoded(assignment)), pointer)
    verify_reconciliation(record, audit)
    no_pending_capture(root, record)
    epic, operation = state["epic"], assignment["operation"]
    index = hash_text(record["claims"])
    claims = {
        review_claim("supersession", epic, operation): pointer,
        review_claim("supersession-parent", epic, operation): hash_text(review.pointer),
        review_claim("quiescence", epic, audit["evidence_sha256"]): pointer,
    }
    check_review_claims(
        root, index, tuple(claims) + (review_claim("disposition", epic, operation),)
    )
    immutable_file(root, f"direct-review-supersession-{pointer}.json", encoded(audit), MAX_BYTES)
    return dict(record, claims=journal_insert(root, index, "", claims), supersession_sha256=pointer)


def record_review(
    root: int,
    state: dict[str, object],
    parent: str,
    payload: dict[str, object],
    review: DirectReview,
) -> dict[str, object]:
    """Prepare one bind, association, receipt, disposition or supersession."""
    operation = payload["operation"]
    prior_index = hash_text(review.record["claims"]) if review.record else None

    if operation == "review-supersede" or review.phase == "superseded":
        if state["status"] != "active":
            raise ValueError("direct review replacement requires an active checkpoint")
        bindings = mapping(state["bindings"])
        if source_bindings(str(bindings["plan"]), str(bindings["profile"])) != bindings:
            raise ValueError("binding drift; authorized rebind required")
    if operation == "review-bind":
        if review.phase == "superseded":
            no_pending_capture(root, review.record)
        if state["status"] != "active" or review.phase not in {"none", "disposed", "superseded"}:
            raise ValueError("direct review binding requires an unoccupied active checkpoint")
        assignment = bind_review(mapping(payload["assignment"]), state, parent, review)
        claims = binding_review_claims(assignment)
        check_review_claims(root, prior_index, tuple(claims))
        index = journal_insert(root, prior_index, "", claims)
        record: dict[str, object] = {
            "assignment": assignment,
            "claims": index,
            "association": None,
            "receipt": None,
            "evidence": None,
            "disposition": None,
        }
    else:
        if state["status"] in {"completed", "transferred"}:
            raise ValueError("direct review owner is closed")
        if not review.record:
            raise ValueError("direct review has no bound assignment")
        record = review.record.copy()
        assignment = mapping(record["assignment"])
        if operation == "review-associate":
            if review.phase != "awaiting_association":
                raise ValueError("direct review native association is already committed")
            assignment_hash = digest(encoded(assignment))
            association = hash_text(payload["association_sha256"])
            start = read_review_capture(root, "start", assignment_hash, association)
            verify_review_start(start, assignment)
            claims = review_start_claims(start)
            check_review_claims(root, prior_index, claims)
            immutable_file(
                root,
                f"direct-review-association-{association}.json",
                encoded(start, MAX_SOURCE_BYTES),
                MAX_SOURCE_BYTES,
            )
            record["claims"] = journal_insert(
                root, prior_index, "", dict.fromkeys(claims, association)
            )
            record["association"] = association
        elif operation == "review-receive":
            if review.phase != "waiting":
                raise ValueError(
                    "direct review receipt requires an unconsumed committed association"
                )
            association = hash_text(record["association"])
            start = review_object(root, "association", association)
            evidence = hash_text(payload["return_evidence_sha256"])
            returned = read_review_capture(root, "return", association, evidence)
            verify_review_return(returned, start, association)
            receipt = hash_text(payload["receipt_sha256"])
            if review_receipt(assignment, association, evidence, returned) != receipt:
                raise ValueError("direct review receipt does not bind the exact return evidence")
            claim = review_claim("message", returned["reviewer"], returned["message_id"])
            check_review_claims(root, prior_index, (claim,))
            immutable_file(
                root,
                f"direct-review-evidence-{evidence}.json",
                encoded(returned, MAX_SOURCE_BYTES),
                MAX_SOURCE_BYTES,
            )
            record["claims"] = journal_insert(root, prior_index, "", {claim: receipt})
            record.update(receipt=receipt, evidence=evidence)
        elif operation == "review-supersede":
            record = supersede_review(root, state, review, hash_text(payload[SUPERSESSION]))
        elif operation == "review-decide":
            decision = mapping(payload["disposition"])
            if decision.keys() != {"receipt_sha256", "decision", "next_disposition"}:
                raise ValueError("direct review disposition fields are incomplete")
            receipt = hash_text(decision["receipt_sha256"])
            if review.phase != "received" or receipt != review.receipt:
                raise ValueError(
                    "direct review disposition requires the exact unacknowledged receipt"
                )
            if text(decision["decision"], 6) not in {"accept", "reject"}:
                raise ValueError("direct review requires an explicit accept or reject")
            text(decision["next_disposition"])
            audit = {
                "owner": assignment["owner"],
                "epic": assignment["epic"],
                "operation": assignment["operation"],
                "generation": assignment["generation"],
                "assignment_sha256": digest(encoded(assignment)),
                "association_sha256": record["association"],
                "receipt_sha256": receipt,
                "return_evidence_sha256": record["evidence"],
                "disposition": decision,
            }
            key = review_claim("disposition", state["epic"], assignment["operation"])
            check_review_claims(root, prior_index, (key,))
            raw = encoded(audit)
            audit_hash = digest(raw)
            immutable_file(root, f"direct-review-disposition-{audit_hash}.json", raw, MAX_BYTES)
            record["claims"] = journal_insert(root, prior_index, "", {key: audit_hash})
            record["disposition"] = decision
        else:
            raise ValueError("direct review settlement operation is unsupported")

    record["previous"] = review.pointer
    return record


def request(args: argparse.Namespace) -> dict[str, object]:
    """Build event identity from its operation and exact public payload."""
    if args.command == "settle":
        bind = getattr(args, "review_bind", None)
        associate = getattr(args, "review_associate", None)
        receive = getattr(args, "review_receive", None)
        decide = getattr(args, "review_decide", None)
        supersede = getattr(args, "review_supersede", None)
        evidence = getattr(args, "review_evidence_sha256", None)
        if (receive is None) != (evidence is None):
            raise ValueError("direct review receipt requires both receipt and evidence digests")
        if bind is not None:
            submitted = parsed(bounded_file(bind))
            if hasattr(args, "check_task"):
                args.check_task(submitted.get("task"))
            return {"operation": "review-bind", "assignment": submitted}
        if associate is not None:
            return {"operation": "review-associate", "association_sha256": hash_text(associate)}
        if receive is not None:
            return {
                "operation": "review-receive",
                "receipt_sha256": hash_text(receive),
                "return_evidence_sha256": hash_text(evidence),
            }
        if supersede is not None:
            return {"operation": "review-supersede", SUPERSESSION: hash_text(supersede)}
        if decide is not None:
            return {"operation": "review-decide", "disposition": parsed(bounded_file(decide))}
        return {
            "operation": "settle",
            "status": args.status,
            "data": validate_data(parsed(bounded_file(args.data))),
        }
    result: dict[str, object] = {"operation": args.command, "authority": text(args.authority)}
    if args.command == "transfer":
        result["successor"] = identity(args.successor, args.successor_session)
    elif args.command == "rebind":
        result["bindings"] = request_bindings(args)
    return result


def update(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Apply exactly one event after owner, review, dedup and revision checks."""
    state, parent = current(root)
    owner = identity(args.owner, args.session)
    if state["owner"] != owner:
        raise ValueError("foreign owner cannot modify this checkpoint")
    review = read_direct_review(root, state)
    review_event = args.command == "settle" and any(
        getattr(args, flag, None) is not None
        for flag in (
            "review_bind",
            "review_associate",
            "review_receive",
            "review_decide",
            "review_supersede",
        )
    )
    if review_event and args.status != "active":
        raise ValueError("direct review settlement cannot set checkpoint status")
    allow_rollover = args.command == "settle" and getattr(args, "rollover", False)
    expected_digest = getattr(args, "expected_digest", None)
    if allow_rollover:
        if expected_digest is None:
            raise ValueError("--rollover requires --expected-digest")
        if args.expected_revision != state["revision"]:
            raise ValueError("stale expected revision")
        if hash_text(expected_digest) != parent:
            raise ValueError("stale expected digest")
        if "journal" not in state:
            raise ValueError("checkpoint requires a qualified journal migration")
    elif review_event:
        if expected_digest is None:
            raise ValueError("direct review settlement requires --expected-digest")
        hash_text(expected_digest)
    elif expected_digest is not None:
        raise ValueError("--expected-digest requires --rollover")

    event_id = text(args.event_id, 200)
    if (
        event_id in cast(list[str], state.get("retired_events", []))
        or indexed_hash(root, state, event_id) is not None
    ):
        raise ValueError("event id is retired by migration")
    payload = request(args)
    request_hash = digest(encoded(payload))
    events = mapping(state["events"])
    if event_id in events:
        if events[event_id] != request_hash:
            raise ValueError("event id reused with a different payload")
        if allow_rollover:
            raise ValueError("event id already consumed")
        result = {"ok": True, "duplicate": True, "digest": parent, "checkpoint": state}
        if review.phase in REVIEW_OPEN:
            result["delivery_effects_allowed"] = False
            result["direct_review"] = review_projection(review)
        return result
    if args.expected_revision != state["revision"]:
        raise ValueError("stale expected revision")
    full = len(events) >= MAX_EVENTS
    if full and not allow_rollover:
        raise ValueError("event journal is full; explicit migration required")

    review_record = None
    if review_event:
        if expected_digest != parent:
            raise ValueError("stale expected digest")
        review_record = record_review(root, state, parent, payload, review)
    elif review.phase in REVIEW_OPEN:
        if review.phase == "superseded" and (
            args.command != "settle" or payload["status"] != "active"
        ):
            raise ValueError("direct review replacement is outstanding")
        if args.command == "resume" and state["status"] == "paused":
            raise ReviewHeld(review)
        if args.command not in {"settle", "resume"} or (
            args.command == "settle"
            and (
                payload["status"] == "completed"
                or (state["status"] == "blocked" and payload["status"] == "active")
            )
        ):
            raise ValueError("direct review obligation must be resolved before this operation")

    if args.command == "settle":
        status = state["status"]
        if not review_event and status in CLOSED:
            raise ValueError("closed owner cannot perform delivery effects")
        if full:
            if not review_event and payload["status"] not in STATUSES - {"transferred"}:
                raise ValueError("invalid settle status")
            rolled = rollover(root, args.expected_revision, parent)
            state, rolled_digest = current(root)
            if (
                rolled_digest != rolled["digest"]
                or state["revision"] != args.expected_revision + 1
                or state["parent_digest"] != parent
                or state["owner"] != owner
                or "journal" not in state
                or state["status"] != status
            ):
                raise ValueError("rollover checkpoint binding mismatch")
            events = mapping(state["events"])
            if events or indexed_hash(root, state, event_id) is not None:
                raise ValueError("rollover did not leave a fresh event window")
            parent = rolled_digest
            if payload["operation"] == "review-bind":
                review_record = record_review(root, state, parent, payload, review)
        if not review_event:
            submitted = mapping(payload["data"])
            previous = cast(list[object], mapping(state["data"]).get("blockers", []))
            if "blockers" not in submitted:
                submitted = {**submitted, "blockers": previous}
            submitted = validate_data(submitted)
            enforce_due(cast(list[object], submitted.get("blockers", [])), previous)
            state["data"], state["status"] = submitted, payload["status"]
    elif args.command == "resume":
        if state["status"] not in {"paused", "transferred"}:
            raise ValueError("only paused/transferred checkpoints may resume")
        state["status"] = "active"
        state["authority_reference"] = payload["authority"]
    elif args.command == "transfer":
        if state["status"] == "completed":
            raise ValueError("completed checkpoint cannot transfer")
        if payload["successor"] == state["owner"]:
            raise ValueError("transfer requires a different successor")
        state["owner"], state["status"] = payload["successor"], "transferred"
        state["authority_reference"] = payload["authority"]
    else:
        state["bindings"] = payload["bindings"]
        state["authority_reference"] = payload["authority"]
    events[event_id] = request_hash
    state["revision"] = next_revision(state)
    state["updated_at"], state["parent_digest"] = timestamp(), parent
    if review_record is not None:
        result = _publish(root, state, review_record=review_record)
        result["review_record_sha256"] = state[REVIEW_LINK]
        result["delivery_effects_allowed"] = False
        result["direct_review"] = review_projection(read_direct_review(root, state))
        return result
    result = _publish(root, state)
    if review.phase in REVIEW_OPEN:
        result["delivery_effects_allowed"] = False
        result["direct_review"] = review_projection(review)
    return result


def consumed_ids(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Answer one bounded batch against the exact caller-bound checkpoint."""
    ids = args.event_id
    if (
        not 1 <= len(ids) <= 4
        or len(set(ids)) != len(ids)
        or not all(B1_EVENT_ID.fullmatch(event_id) for event_id in ids)
        or args.expected_revision < 0
    ):
        raise ReadUnavailable("invalid_request")
    try:
        owner = identity(args.owner, args.session)
        expected_digest = hash_text(args.expected_digest)
    except ValueError as error:
        raise ReadUnavailable("invalid_request") from error
    state, current_digest = current(root)
    if state["owner"] != owner:
        raise ReadUnavailable("owner_mismatch")
    if state["revision"] != args.expected_revision or current_digest != expected_digest:
        raise ReadUnavailable("stale_checkpoint")

    events = mapping(state["events"])
    retired = validate_retired_events(state.get("retired_events", []))
    # The one cutover revision preserves the event window without adding an event.
    inline_revision = len(events) + int(OWNER_CUTOVER in state)
    complete = (
        "journal" in state or "retired_events" in state or state["revision"] == inline_revision
    )
    results = []
    for event_id in ids:
        archived = indexed_hash(root, state, event_id) is not None
        consumed = archived or event_id in events or event_id in retired
        if not consumed and not complete:
            raise ReadUnavailable("unsupported_journal")
        results.append({"event_id": event_id, "status": "consumed" if consumed else "unconsumed"})
    return {
        "schema_version": 1,
        "ok": True,
        "owner": owner,
        "revision": state["revision"],
        "checkpoint_sha256": current_digest,
        "results": results,
    }


def inspect(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Render the current summary; old owner wakes remain effect-ineligible."""
    state, state_hash = current(root)
    owner = getattr(args, "owner", None)
    session = getattr(args, "session", None)
    operation = getattr(args, "review_operation", None)
    supersession = getattr(args, "review_supersession", None)
    owner_bound = (
        args.command == "prompt"
        or owner is not None
        or session is not None
        or operation is not None
        or supersession is not None
    )
    if owner_bound and state["owner"] != identity(owner, session):
        if args.command == "prompt":
            raise ValueError("heartbeat target is not the current owner")
        raise ValueError("direct review inspection requires the current owner")
    review = read_direct_review(root, state)
    result: dict[str, object] = {
        "ok": True,
        "digest": state_hash,
        "checkpoint": state,
        "wake_maintenance": wake_maintenance(state),
    }
    if supersession is not None:
        result["direct_review"] = read_review_supersession(root, state, review, supersession)
        result["delivery_effects_allowed"] = False
    elif operation is not None:
        result["direct_review"] = read_review_disposition(root, state, review, operation)
    elif owner_bound and (
        review.phase in REVIEW_OPEN
        or (
            args.command == "inspect"
            and review.phase == "disposed"
            and mapping(review.record["assignment"])["owner"] == state["owner"]
        )
    ):
        result["direct_review"] = review_projection(
            review, include_result=args.command == "inspect"
        )
    if review.phase == "superseded":
        result["delivery_effects_allowed"] = False
    if args.command == "prompt":
        eligible = state["status"] == "active" and review.phase not in REVIEW_OPEN
        result["delivery_effects_allowed"] = eligible
        bindings = mapping(state["bindings"])
        actual = source_bindings(str(bindings["plan"]), str(bindings["profile"]))
        if actual != bindings:
            raise ValueError("binding drift; authorized rebind required")
        blockers, overdue, oldest = blocker_projection(
            root, state, include_deadlines=review.phase in REVIEW_OPEN
        )
        result["blockers"] = blockers
        oldest_text = "unknown" if oldest is None else f"{oldest:.1f}h"
        blocker_text = (
            "Blockers: none. "
            if not blockers
            else f"Blockers ({len(blockers)}; {overdue} overdue; "
            f"oldest {oldest_text}): " + " | ".join(blockers) + ". "
        )
        if review.phase in REVIEW_OPEN:
            instructions = {
                "awaiting_association": (
                    "Record the independently observed native input and turn when available."
                ),
                "waiting": "Wait for the independently verified direct review return.",
                "received": "Inspect the committed receipt and record the owner disposition.",
                "superseded": "The same review gate requires a separately authorized replacement.",
            }
            result["prompt"] = (
                f"Epic {state['epic']}, revision {state['revision']}, "
                f"status {state['status']}. {instructions[review.phase]} "
                "Delivery effects are held while this review is outstanding. "
                + blocker_text
                + (
                    "Check each blocker's resumption trigger and record verified progress. "
                    "Advance means adding or updating a recorded artifact reference, "
                    "or clearing a resolved blocker. Editing text is not an advance. "
                    "If a blocker's previous or submitted explicit deadline has "
                    "passed, carrying it requires a new nonempty artifact reference. "
                    "Surrounding whitespace does not make a reference new. "
                    if blockers
                    else ""
                )
                + "Checkpoint before ending."
            )
            del result["checkpoint"]
            result.update({key: state[key] for key in ("owner", "revision", "status", "bindings")})
            return result
        data = mapping(state["data"])
        progress = {
            "summary": str(data.get("summary", ""))[:1500],
            "next_actions": [
                str(item)[:300] for item in cast(list[object], data.get("next_actions", []))
            ],
        }
        result["prompt"] = (
            f"Read {bindings['plan']} (SHA-256 {bindings['plan_sha256']}) "
            f"and {bindings['profile']} "
            f"(SHA-256 {bindings['profile_sha256']}). "
            f"Current checkpoint: {args.state}/checkpoint.json. "
            f"Epic {state['epic']}; revision {state['revision']}; "
            f"status {state['status']}; owner {args.owner}. "
            "Follow autonomous-tpm-operation. Deduplicate callbacks, preserve "
            "one writer, do not interrupt active children. "
            + (
                "Continue eligible work under recorded standing authority. "
                if eligible
                else "No delivery effects in this state. "
            )
            + (
                "Dependency readback and owner maintenance only; delivery "
                "resumes after observed changed prerequisite evidence. "
                if state["status"] == "blocked"
                else ""
            )
            + "Checkpoint before ending. "
            + blocker_text
            + "Do not retry an unchanged authentication, capacity or "
            "permission failure. For every blocker listed above, act or "
            "advance it this turn. Advance means a recorded artifact "
            "reference added or updated, or the blocker removed; editing "
            "text is not an advance. With a custody wait, dispatch the owner "
            "and record the dispatch reference. If a blocker's previous or "
            "submitted explicit deadline has passed, carrying it requires a "
            "new nonempty artifact reference. Surrounding whitespace does "
            "not make a reference new. "
            + "Current progress: "
            + encoded(progress).decode().strip()
            + " Wake maintenance (advisory; verify native state and existing "
            "authority): " + encoded(result["wake_maintenance"]).decode().strip()
        )
        del result["checkpoint"]
        result.update({key: state[key] for key in ("owner", "revision", "status", "bindings")})
    return result


def refusal_code(message: str) -> str:
    """Map a refusal message to one stable, countable cause code."""
    for prefix, code in REFUSAL_RULES:
        if message.startswith(prefix):
            return code
    return "other"


def checkpoint_snapshot(root: int) -> dict[str, object]:
    """Read current revision, digest and epic without trusting the effect."""
    try:
        raw = read_at(root, "checkpoint.json")
        state = parsed(raw)
    except (OSError, ValueError, TypeError, RecursionError):
        return {}
    revision = state.get("revision")
    epic = state.get("epic")
    return {
        "revision": revision if type(revision) is int else None,
        "sha256": digest(raw),
        "epic": epic[:40] if isinstance(epic, str) else None,
    }


def write_all(fd: int, raw: bytes) -> None:
    """Persist every byte or fail; a short write is never success."""
    remaining = memoryview(raw)
    while remaining:
        written = os.write(fd, remaining)
        if written <= 0:
            raise OSError("refusal ledger write made no progress")
        remaining = remaining[written:]


def complete_refusal_tail(fd: int) -> None:
    """Terminate a partial line left by an interrupted ledger append."""
    size = os.fstat(fd).st_size
    if size and os.pread(fd, 1, size - 1) != b"\n":
        write_all(fd, b"\n")


def trim_refusal(record: dict[str, object]) -> bool:
    """Halve the longest nonempty optional diagnostic text in one record."""
    targets: list[tuple[dict[str, object], str]] = []
    for key in ("error", "state", "artifact"):
        value = record.get(key)
        if isinstance(value, str) and value:
            targets.append((record, key))
    inputs = record.get("input")
    if isinstance(inputs, dict):
        for key in ("data", "event_id"):
            value = inputs.get(key)
            if isinstance(value, str) and value:
                targets.append((inputs, key))
    if not targets:
        return False
    holder, key = max(targets, key=lambda item: len(cast(str, item[0][item[1]])))
    value = cast(str, holder[key])
    holder[key] = value[: len(value) // 2]
    return True


def fitted_refusal(record: dict[str, object]) -> bytes:
    """Serialize one refusal inside its budget, keeping the supplied cause."""
    while True:
        try:
            return encoded(record, MAX_REFUSAL_RECORD_BYTES)
        except ValueError:
            if not trim_refusal(record):
                raise


def append_refusal(root: int, record: dict[str, object]) -> None:
    """Append one durable audit line outside the checkpoint byte budget."""
    raw = fitted_refusal(record)
    fd = os.open(
        REFUSAL_LEDGER,
        os.O_RDWR | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW | os.O_NONBLOCK,
        0o600,
        dir_fd=root,
    )
    try:
        safe_file(fd)
        fcntl.flock(fd, fcntl.LOCK_EX)
        complete_refusal_tail(fd)
        write_all(fd, raw)
        os.fsync(fd)
        os.fsync(root)  # persist a newly created ledger name before the ack
    finally:
        os.close(fd)


def refusal_arguments(args: argparse.Namespace | None) -> dict[str, object]:
    """Capture bounded, non-secret inputs that identify the refused call."""
    if args is None:
        return {}
    result: dict[str, object] = {}
    authority = getattr(args, "authority", None)
    if isinstance(authority, str) and authority:
        result["authority_sha256"] = digest(authority.encode())
    event_id = getattr(args, "event_id", None)
    if isinstance(event_id, str):
        result["event_id"] = event_id[:200]
    elif isinstance(event_id, list):
        result["event_ids"] = [str(item)[:200] for item in event_id[:4]]
    expected = getattr(args, "expected_revision", None)
    if isinstance(expected, int):
        result["expected_revision"] = expected
    status = getattr(args, "status", None)
    if isinstance(status, str):
        result["status"] = status
    data = getattr(args, "data", None)
    if isinstance(data, str):
        result["data"] = data[:1024]
        with contextlib.suppress(OSError, ValueError):
            raw = bounded_file(data, MAX_SOURCE_BYTES)
            result["data_sha256"] = digest(raw)
            result["data_bytes"] = len(raw)
    return result


def record_refusal(
    path: object,
    *,
    command: object,
    code: str,
    error: object,
    error_type: str,
    args: argparse.Namespace | None,
) -> bool:
    """Append one refusal record; a log failure never masks the refusal."""
    try:
        if not isinstance(path, str) or not Path(path).is_absolute():
            return False
        root = directory(path)
        try:
            snapshot = checkpoint_snapshot(root)
            record: dict[str, object] = {
                "schema": REFUSAL_SCHEMA,
                "at": timestamp(),
                "source": "helper",
                "command": command[:40] if isinstance(command, str) else None,
                "code": code,
                "error": str(error)[:4000],
                "error_type": error_type,
                "exit": 1,
                "state": path[:1024],
                "epic": snapshot.pop("epic", None),
                "owner": None,
                "input": refusal_arguments(args),
                "checkpoint": snapshot,
            }
            owner = getattr(args, "owner", None)
            if isinstance(owner, str):
                with contextlib.suppress(ValueError):
                    record["owner"] = native(owner)
            append_refusal(root, record)
            return True
        finally:
            os.close(root)
    except (OSError, ValueError, TypeError, RecursionError):
        return False


def refusal_records(root: int) -> tuple[list[dict[str, object]], int, bool]:
    """Read the newest bounded ledger tail and report whether it was cut."""
    try:
        fd = os.open(REFUSAL_LEDGER, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=root)
    except FileNotFoundError:
        return [], 0, False
    try:
        safe_file(fd)
        info = os.fstat(fd)
        start = max(0, info.st_size - MAX_REFUSAL_LEDGER_READ)
        os.lseek(fd, start, os.SEEK_SET)
        with os.fdopen(fd, "rb", closefd=False) as source:
            raw = source.read(MAX_REFUSAL_LEDGER_READ)
    finally:
        os.close(fd)
    lines = raw.split(b"\n")
    if start and lines:
        lines = lines[1:]
    records: list[dict[str, object]] = []
    invalid = 0
    for line in lines:
        if not line.strip():
            continue
        try:
            records.append(parsed(line))
        except (ValueError, TypeError, RecursionError):
            invalid += 1
    truncated = start > 0 or len(records) > MAX_REFUSAL_RECORDS
    return records[-MAX_REFUSAL_RECORDS:], invalid, truncated


def refusal_summary(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Report refusal frequency and causes from the append-only ledger."""
    if not 1 <= args.limit <= 200:
        raise ValueError("invalid refusal limit")
    records, invalid, truncated = refusal_records(root)
    codes: Counter[str] = Counter()
    commands: Counter[str] = Counter()
    epics: Counter[str] = Counter()
    days: Counter[str] = Counter()
    for record in records:
        codes[str(record.get("code") or "other")] += 1
        commands[str(record.get("command") or record.get("source") or "external")] += 1
        epics[str(record.get("epic") or "unknown")] += 1
        day = str(record.get("at") or "")[:10]
        if day:
            days[day] += 1
    return {
        "schema_version": 1,
        "ok": True,
        "ledger": str(Path(args.state) / REFUSAL_LEDGER),
        "total": len(records),
        "invalid_lines": invalid,
        "truncated": truncated,
        "counts_scope": "bounded_window" if truncated else "complete",
        "first_at": records[0].get("at") if records else None,
        "last_at": records[-1].get("at") if records else None,
        "by_code": dict(sorted(codes.items())),
        "by_command": dict(sorted(commands.items())),
        "by_epic": dict(sorted(epics.items())),
        "by_day": dict(sorted(days.items())),
        "recent": records[-args.limit :],
    }


def log_refusal(root: int, args: argparse.Namespace) -> dict[str, object]:
    """Record an external stop without touching checkpoint state."""
    code = text(args.code, 64)
    if REFUSAL_CODE.fullmatch(code) is None:
        raise ValueError("invalid refusal code")
    owner = identity(args.owner, args.session)
    snapshot = checkpoint_snapshot(root)
    record: dict[str, object] = {
        "schema": REFUSAL_SCHEMA,
        "at": timestamp(),
        "source": "external",
        "command": None,
        "code": code,
        "error": text(args.error, 4000),
        "error_type": None,
        "exit": None,
        "state": args.state[:1024],
        "epic": snapshot.pop("epic", None),
        "owner": owner["native_id"],
        "input": {},
        "checkpoint": snapshot,
    }
    if args.artifact:
        record["artifact"] = text(args.artifact, 1500)
    append_refusal(root, record)
    return {
        "ok": True,
        "code": code,
        "at": record["at"],
        "ledger": str(Path(args.state) / REFUSAL_LEDGER),
    }


class JsonParser(argparse.ArgumentParser):
    """Keep invalid CLI invocation responses machine-readable."""

    def error(self, message: str) -> None:
        """Report parse errors through the same JSON failure boundary."""
        raise ValueError(message)


def parser(*, scoped: bool = False) -> argparse.ArgumentParser:
    """Define explicit effect commands and their expected revision inputs."""
    result = JsonParser(description=__doc__)
    commands = result.add_subparsers(dest="command", required=True)
    for command in (
        "init",
        "settle",
        "inspect",
        "prompt",
        "transfer",
        "resume",
        "rebind",
        "consumed-ids",
        "refusals",
        "log-refusal",
        "owner-cutover",
    ):
        child = commands.add_parser(command, allow_abbrev=not scoped)
        if not scoped:
            child.add_argument("--state", required=True)
        if command == "inspect":
            child.add_argument("--owner")
            child.add_argument("--session")
            lookup = child.add_mutually_exclusive_group()
            lookup.add_argument(
                "--review-operation", help="read a durable owner disposition by operation ID"
            )
            lookup.add_argument(
                "--review-supersession",
                help="read an owner supersession without a verdict by operation ID",
            )
            continue
        if command == "refusals":
            child.add_argument("--limit", type=int, default=10)
            continue
        child.add_argument("--owner", required=True)
        child.add_argument("--session", required=True)
        if command == "prompt":
            continue
        if command == "log-refusal":
            child.add_argument("--code", required=True)
            child.add_argument("--error", required=True)
            child.add_argument("--artifact")
            continue
        if command == "init":
            for flag in (
                ("plan", "authority") if scoped else ("epic", "plan", "profile", "authority")
            ):
                child.add_argument("--" + flag, required=True)
            child.add_argument("--surface", default=PASEO_SURFACE)
            continue
        child.add_argument("--expected-revision", type=int, required=True)
        if command == "owner-cutover":
            child.add_argument("--expected-digest", required=True)
            continue
        if command == "consumed-ids":
            child.add_argument("--expected-digest", required=True)
            child.add_argument("--event-id", action="append", required=True)
            continue
        child.add_argument("--event-id", required=True)
        if command == "settle":
            submission = child.add_mutually_exclusive_group(required=True)
            submission.add_argument("--data")
            submission.add_argument(
                "--review-bind",
                metavar="ASSIGNMENT_JSON",
                help="bind direct review intent before dispatch",
            )
            submission.add_argument(
                "--review-associate",
                metavar="START_SHA256",
                help="commit the private owner capture of native input and turn",
            )
            submission.add_argument(
                "--review-receive",
                metavar="RECEIPT_SHA256",
                help="commit receipt of the independently verified return",
            )
            submission.add_argument(
                "--review-supersede",
                metavar="CAPTURE_SHA256",
                help="record owner reconciliation without a return or verdict",
            )
            submission.add_argument(
                "--review-decide",
                metavar="DISPOSITION_JSON",
                help="acknowledge one receipt with an owner disposition",
            )
            child.add_argument(
                "--review-evidence-sha256",
                metavar="RETURN_SHA256",
                help="exact private owner return capture for --review-receive",
            )
            child.add_argument(
                "--rollover", action="store_true", help="roll over a full qualified journal"
            )
            child.add_argument(
                "--expected-digest", help="exact checkpoint SHA-256 for rollover or review"
            )
            child.add_argument(
                "--status", choices=sorted(STATUSES - {"transferred"}), default="active"
            )
        else:
            child.add_argument("--authority", required=True)
        if command == "transfer":
            child.add_argument("--successor", required=True)
            child.add_argument("--successor-session", required=True)
        if command == "rebind":
            child.add_argument("--plan", required=True)
            if not scoped:
                child.add_argument("--profile", required=True)
    return result


def option(arguments: list[str], name: str) -> str | None:
    """Recover one option value even when full parsing refuses the call."""
    for index, value in enumerate(arguments):
        if value == name and index + 1 < len(arguments):
            return arguments[index + 1]
        if value.startswith(name + "="):
            return value.split("=", 1)[1]
    return None


def _apply_locked(root: int, request: argparse.Namespace) -> dict[str, object]:
    """Run one operation under the checkpoint writer lock."""
    if request.command == "init":
        return initialize(root, request)
    if request.command == "owner-cutover":
        return owner_cutover(root, request)
    if request.command == "consumed-ids":
        return consumed_ids(root, request)
    _recover_pending_review(
        root,
        owner=getattr(request, "owner", None),
        session=getattr(request, "session", None),
    )
    if request.command in {"inspect", "prompt"}:
        return inspect(root, request)
    return update(root, request)


def main(argv: list[str] | None = None, *, scope=None) -> int:
    """Emit machine JSON; failure never authorizes a runtime effect."""
    arguments = sys.argv[1:] if argv is None else argv
    query = arguments[:1] == ["consumed-ids"]
    reason = "invalid_request"
    command = (
        arguments[0][:40]
        if arguments and re.fullmatch(r"[a-z][a-z0-9-]{0,39}", arguments[0])
        else None
    )
    state_path = None if scope else option(arguments, "--state")
    request: argparse.Namespace | None = None
    try:
        if scope is not None:
            options = [a.partition("=")[0] for a in arguments if a.startswith("--")]
            if any(
                n > 1 and not (query and name == "--event-id")
                for name, n in Counter(options).items()
            ):
                raise ValueError("duplicate checkpoint option")
        request = parser(scoped=scope is not None).parse_args(arguments)
        if scope is not None:
            # Choose the folder only from the enrolled project, even on parse errors.
            scope.bind(request)
        command = request.command
        if scope is None:
            state_path = request.state
        reason = "stale_checkpoint"
        if request.command == "refusals":
            root = directory(request.state)
            try:
                if scope is not None:
                    scope.verify(root, request)
                result = refusal_summary(root, request)
            finally:
                os.close(root)
        elif request.command == "log-refusal":
            root = directory(request.state)
            try:
                if scope is not None:
                    scope.verify(root, request)
                result = log_refusal(root, request)
            finally:
                os.close(root)
        else:
            with locked(request.state, request.command == "init") as root:
                select = scope is not None and scope.verify(root, request)

                def apply():
                    nonlocal state_path
                    state_path = request.state
                    return _apply_locked(root, request)

                result = scope.select(request, apply) if select else apply()
        print(json.dumps(result, sort_keys=True, allow_nan=False))
        return 0
    except (OSError, ValueError, TypeError, RecursionError) as error:
        message = str(error)
        code = message if isinstance(error, ReadUnavailable) else refusal_code(message)
        logged = record_refusal(
            state_path,
            command=command,
            code=code,
            error=message,
            error_type=type(error).__name__,
            args=request,
        )
        if query:
            if isinstance(error, ReadUnavailable):
                reason = message
            print(
                json.dumps(
                    {"schema_version": 1, "ok": False, "status": "unknown", "reason": reason}
                )
            )
        else:
            response: dict[str, object] = {
                "ok": False,
                "error": message,
                "code": code,
                "refusal_logged": logged,
            }
            if isinstance(error, ReviewHeld):
                response.update(direct_review=error.review, delivery_effects_allowed=False)
            print(json.dumps(response))
        return 1


if __name__ == "__main__":
    sys.exit(main())

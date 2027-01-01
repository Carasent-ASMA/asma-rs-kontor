"""Versioned private project registration records (`source.json`).

Schema version 1 carries ``schema_version``, an absolute canonical
``config_dir``, the project identity digest and ``source`` (``local`` or
``tracked``). Legacy unversioned records stay readable; every new write uses
version 1. The Rust resolver in ``crates/kontor-config`` implements the same
contract for the CLI and service consumers.
"""

from __future__ import annotations

import json
import os
import re
import stat
import tempfile
from pathlib import Path

from . import guidance
from .tracking import SelectionError

SCHEMA_VERSION = 1
MAX_RECORD_BYTES = 64 * 1024
LEGACY_WATCH_CONFIG_DIR = "legacy_watch_config_dir"
_PROJECT_ID = re.compile(r"[0-9a-f]{64}\Z")


def _unreadable(path: Path) -> str:
    return f"Project record is unreadable: {path}"


def _has_surrogate(value: object) -> bool:
    """Whether JSON text or a key contains a lone Unicode surrogate."""
    if isinstance(value, str):
        try:
            value.encode("utf-8")
        except UnicodeEncodeError:
            return True
        return False
    if isinstance(value, dict):
        return any(
            _has_surrogate(key) or _has_surrogate(item)
            for key, item in value.items()
        )
    if isinstance(value, list):
        return any(_has_surrogate(item) for item in value)
    return False


def validate(value: object) -> dict:
    """Validate one registration mapping and return it unchanged."""
    if not isinstance(value, dict) or not all(isinstance(key, str) for key in value):
        raise SelectionError("Invalid project registration record.")
    if _has_surrogate(value):
        raise SelectionError("Project registration contains invalid Unicode.")
    if "schema_version" in value:
        version = value["schema_version"]
        if type(version) is not int or version != SCHEMA_VERSION:
            raise SelectionError("Unsupported project registration schema_version.")
    folder = value.get("config_dir")
    if not isinstance(folder, str) or not folder.strip():
        raise SelectionError("Project registration has no usable config folder.")
    if not Path(folder).is_absolute():
        raise SelectionError("Project registration does not name an absolute folder.")
    if (
        "\x00" in folder
        or folder.startswith("//")
        or str(Path(folder)) != folder
        or ".." in Path(folder).parts
    ):
        raise SelectionError("Project registration requires a canonical folder.")
    project = value.get("project")
    if not isinstance(project, str) or not _PROJECT_ID.fullmatch(project):
        raise SelectionError("Project registration has no valid project identity.")
    source = value.get("source")
    if not isinstance(source, str) or source not in {"local", "tracked"}:
        raise SelectionError("Project registration has an unknown source.")
    if LEGACY_WATCH_CONFIG_DIR in value:
        legacy = value[LEGACY_WATCH_CONFIG_DIR]
        if (
            source != "local"
            or not isinstance(legacy, str)
            or not legacy.strip()
            or "\x00" in legacy
            or not Path(legacy).is_absolute()
            or legacy.startswith("//")
            or str(Path(legacy)) != legacy
            or ".." in Path(legacy).parts
        ):
            raise SelectionError("Invalid legacy watcher configuration folder.")
    if "pending_snapshot" in value and (
        source != "local" or not isinstance(value["pending_snapshot"], str)
        or not _PROJECT_ID.fullmatch(value["pending_snapshot"])
    ):
        raise SelectionError("Invalid pending snapshot.")
    return value


def binding(value: dict) -> dict:
    """A pending mirror is publication state, independent of the folder binding."""
    return {k: v for k, v in value.items() if k != "pending_snapshot"}


def is_legacy(value: dict) -> bool:
    """Whether a validated mapping predates the versioned record schema."""
    return "schema_version" not in value


def with_version(value: dict) -> dict:
    """Return a copy carrying schema version 1."""
    return {**value, "schema_version": SCHEMA_VERSION}


def same_binding(left: dict, right: dict) -> bool:
    """Compare two registrations ignoring a legacy missing version and migration note."""

    def comparable(value: dict) -> dict:
        result = binding(with_version(validate(value)))
        result.pop(LEGACY_WATCH_CONFIG_DIR, None)
        return result

    return comparable(left) == comparable(right)


def watch_binding(value: dict, *, config_dir: str | None = None) -> dict:
    """Return the stable local binding fields a watcher grant depends on.

    Schema version, publication state and unrelated metadata never change the
    grant identity. A different folder, project identity, source or shared
    fleet does.
    """
    validated = validate(value)
    if validated["source"] != "local":
        raise SelectionError("Expected a local project.")
    if config_dir is not None and (
        not isinstance(config_dir, str)
        or not config_dir.strip()
        or "\x00" in config_dir
        or not Path(config_dir).is_absolute()
        or config_dir.startswith("//")
        or str(Path(config_dir)) != config_dir
        or ".." in Path(config_dir).parts
    ):
        raise SelectionError("Invalid legacy watcher configuration folder.")
    stable = {
        "config_dir": validated["config_dir"] if config_dir is None else config_dir,
        "project": validated["project"],
        "source": validated["source"],
    }
    if "shared_fleet" in validated:
        stable["shared_fleet"] = validated["shared_fleet"]
    return stable


def matches_identity_directory(record: Path, value: dict) -> bool:
    """Whether a record lives under its own project identity directory."""
    return record.parent.name == value["project"]


def _repair_local_note(value: object) -> dict | None:
    """Drop an invalid local migration note only while an explicit bind rewrites it."""
    if not (
        isinstance(value, dict)
        and value.get("source") == "local"
        and LEGACY_WATCH_CONFIG_DIR in value
    ):
        return None
    candidate = {
        key: item for key, item in value.items() if key != LEGACY_WATCH_CONFIG_DIR
    }
    if _has_surrogate(candidate):
        return None
    try:
        return validate(candidate)
    except SelectionError:
        return None


def read(path: Path, *, repair_legacy_note: bool = False) -> dict:
    """Read and validate one private registration record without following links.

    ``repair_legacy_note`` is used only by an explicit local bind. It may drop
    an invalid migration note while requiring every other field to validate.
    """
    try:
        if path.parent.is_symlink():
            raise SelectionError(f"Linked project registration: {path.parent}")
        info = path.lstat()
    except OSError:
        raise SelectionError(_unreadable(path)) from None
    if not stat.S_ISREG(info.st_mode):
        raise SelectionError(f"Project record is not a regular file: {path}")
    if info.st_uid != os.getuid():
        raise SelectionError(f"Project record is not owned by you: {path}")
    if info.st_mode & 0o022:
        raise SelectionError(f"Project record is writable by group or others: {path}")
    try:
        value, _ = guidance._json(path, limit=MAX_RECORD_BYTES)
        json.dumps(value, allow_nan=False)
    except (OSError, ValueError, guidance.GuidanceError):
        raise SelectionError(_unreadable(path)) from None
    if _has_surrogate(value):
        repaired = _repair_local_note(value) if repair_legacy_note else None
        if repaired is None:
            raise SelectionError(_unreadable(path))
        return repaired
    try:
        return validate(value)
    except SelectionError as exc:
        if repair_legacy_note:
            repaired = _repair_local_note(value)
            if repaired is not None:
                return repaired
        raise SelectionError(f"Project record is invalid: {path}. {exc}") from None


def write(path: Path, value: dict) -> None:
    """Atomically write one private registration record with mode 0600."""
    validated = with_version(validate(value))
    write_bytes(
        path,
        (json.dumps(validated, indent=2, sort_keys=True) + "\n").encode("utf-8"),
    )


def write_bytes(path: Path, raw: bytes) -> None:
    """Atomically replace and flush one private record with the exact bytes."""
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.TemporaryDirectory(dir=path.parent) as staging:
        temporary = Path(staging) / path.name
        with open(temporary, "wb") as output:
            output.write(raw)
            output.flush()
            temporary.chmod(0o600)
            os.fsync(output.fileno())
        os.replace(temporary, path)
        if os.name == "posix":
            directory = os.open(
                path.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
            )
            try:
                os.fsync(directory)
            finally:
                os.close(directory)

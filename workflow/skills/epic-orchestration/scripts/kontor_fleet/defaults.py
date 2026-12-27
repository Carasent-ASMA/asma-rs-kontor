"""Three-way updates for editable project starters. Never select or activate a folder."""

from __future__ import annotations

import json
import os
import re
import stat
import tempfile
from pathlib import Path

from . import direct, guidance, project, release, tracking


def _name(value: str) -> str:
    if not all(
        re.fullmatch(r"[A-Za-z0-9_.-]+", part) and part.lower() not in {".", "..", ".git"}
        for part in value.split("/")
    ):
        raise ValueError("Invalid defaults file name.")
    return value


def _read(path: Path) -> bytes | None:
    if path.resolve() != path:
        raise ValueError("Linked defaults path.")
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > 4 * 1024 * 1024:
        raise ValueError("Unsafe defaults file.")
    return release.read(path.parent, path.name)


def _files(root: Path) -> dict[str, bytes]:
    """Read a verified defaults directory, never a working project as a baseline."""
    files = {}
    for path in project._folder(root).rglob("*"):
        if path.is_symlink():
            raise ValueError("Linked defaults input.")
        if not path.is_dir():
            data = _read(path)
            if data is None:
                raise ValueError("Default disappeared during inspection.")
            files[_name(path.relative_to(root).as_posix())] = data
    if not files or len({k.casefold() for k in files}) != len(files):
        raise ValueError("Empty or ambiguous defaults directory.")
    return files


def _installed() -> dict[str, bytes]:
    """Only the installed initializer defines the starter and its opt-in exclusions."""
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve() / "starter"
        result = direct._mapping(
            direct._query(
                [
                    "kontor",
                    "--tier",
                    "operator",
                    "project-init",
                    "--config-dir",
                    str(root),
                ]
            )
        )
        body = direct._mapping(result.get("body"))
        if (
            result.get("tool") != "kontor_project_init"
            or result.get("status") != 200
            or body.get("status") != "created"
            or body.get("unknown_count") != 0
        ):
            raise ValueError("Installed defaults could not be verified.")
        expected = direct._index(body.get("files"), "path")
        files = _files(root)
        if files.keys() != expected.keys() or any(
            row.get("state") != "default"
            or row.get("sha256") != row.get("default_sha256")
            or release.sha(files[name]) != row.get("default_sha256")
            for name, row in expected.items()
        ):
            raise ValueError("Installed defaults differ from the initialization receipt.")
        return files


def _base(raw: bytes, target: str) -> dict[str, str]:
    doc = direct._mapping(json.loads(raw, object_pairs_hook=direct._unique))
    files = direct._mapping(doc.get("files"))
    if doc.get("schema") != "kontor/defaults@1" or doc.get("destination") != target or not files:
        raise ValueError("Invalid or unrelated defaults baseline.")
    return {_name(key): guidance._sha(value) for key, value in files.items()}


def _action(name: str, local: str | None, old: str | None, new: str | None, first: bool) -> str:
    if new is None:
        return "retired"  # Default removal never authorizes deleting a local file.
    if local == new:
        return "current"
    if first or old == new:
        return "preserve" if local is not None else "deleted"
    if local != old:
        return "conflict"
    # Even example and schema YAML may be selected as live project policy.
    if not name.endswith((".md", ".txt")):
        return "review"
    return "add" if old is None else "update"


def _publish(config: Path, changes: list[tuple[Path, bytes | None, bytes]]) -> None:
    """Write the fingerprint last. Roll back only bytes still owned by this attempt."""
    written = []
    created = []
    try:
        for path, old, new in changes:
            missing = []
            folder = path.parent
            while not folder.exists():
                # A missing mount, installation or state root is never a new target.
                if folder == config or not folder.is_relative_to(config):
                    raise ValueError("Defaults installation disappeared.")
                missing.append(folder)
                folder = folder.parent
            for directory in reversed(missing):
                if directory.resolve() != directory:
                    raise ValueError("Defaults directory changed.")
                directory.mkdir(mode=0o700)
                created.append(directory)
            if _read(path) != old:
                raise ValueError("Concurrent defaults edit.")
            written.append((path, old, new))
            release.atomic(path, new)
        if any(_read(path) != new for path, _, new in written):
            raise ValueError("Defaults readback changed.")
    except BaseException:
        incomplete = False
        for path, old, new in reversed(written):
            try:
                if _read(path) == new:
                    if old is None:
                        path.unlink()
                    else:
                        release.atomic(path, old)
            except (OSError, ValueError):
                incomplete = True
        for directory in reversed(created):
            try:
                if directory.resolve() == directory and not any(directory.iterdir()):
                    directory.rmdir()
            except OSError:
                incomplete = True
        if incomplete:
            raise ValueError("Defaults rollback incomplete. Verify the installation.") from None
        raise


def update(
    config: Path, manifest: Path, *, source: Path | None = None, apply: bool = False
) -> dict:
    """Preview or apply one defaults release to an existing, editable installation.

    Use an external private manifest. A caller supplying source must have
    independently verified its release. The first apply records upstream hashes
    only, including for absent files, so local deletions remain intentional.
    """
    config = project._folder(config)
    project._folder(manifest.parent)
    if manifest.is_relative_to(config) or manifest.resolve() != manifest:
        raise ValueError("Keep the defaults baseline outside the project.")
    if source is not None and (
        source.is_relative_to(config)
        or config.is_relative_to(source)
        or manifest.is_relative_to(source)
    ):
        raise ValueError("Supply separate verified defaults.")
    incoming = _installed() if source is None else _files(source)
    fingerprints = {key: release.sha(data) for key, data in incoming.items()}
    target = release.sha(os.fsencode(config))
    with tracking.selection_lock(manifest):
        project._folder(config)
        raw = _read(manifest)
        if raw is not None:
            info = manifest.lstat()
            if info.st_uid != os.getuid() or info.st_mode & 0o077:
                raise ValueError("Expected a private defaults baseline.")
        base = {} if raw is None else _base(raw, target)
        names = sorted(base.keys() | fingerprints.keys())
        if len({k.casefold() for k in names}) != len(names):
            raise ValueError("Ambiguous defaults upgrade.")
        report = []
        conflicts = []
        changes = []
        for name in names:
            path = config / name
            local = _read(path)
            digest = release.sha(local) if local is not None else None
            action = _action(name, digest, base.get(name), fingerprints.get(name), raw is None)
            report.append({"path": name, "action": action})
            if action in ("review", "conflict"):
                conflicts.append(name)
            elif action in ("add", "update"):
                changes.append((path, local, incoming[name]))
        # Keep retired hashes so a later reintroduction cannot resurrect a deleted file.
        state = {
            "schema": "kontor/defaults@1",
            "destination": target,
            "files": base | fingerprints,
        }
        data = (json.dumps(state, sort_keys=True, indent=2) + "\n").encode()
        if data != raw:
            changes.append((manifest, raw, data))
        status = "held" if conflicts else "preview" if changes else "unchanged"
        if apply and status == "preview":
            _publish(config, changes)
            status = "applied"
        return {"status": status, "files": report, "conflicts": conflicts}

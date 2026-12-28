"""Reconcile one merged project fleet with installed configuration folders.

The release owner supplies the checkout and installation destinations. Pin
--expected-revision to the reviewed full commit ID when applying or retrying. Only
previously published bytes are eligible for replacement. --merged-source reads
only that pinned origin/master commit. --expected-project can pin the project
independently of the source checkout. The daemon uses its own preview, publish
and activation cycle.
No scheduler, checkout mutation, runtime defaults or provider calls.
"""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import stat
import os
import re
from pathlib import Path
import subprocess
import tempfile


import yaml

FILES = (
    "fleet-metadata.yml",
    "pr-desk-fleet.yml",
    "workflow-pack.yml",
    "orchestration.yml",
    "fleet.yml",
)
SOURCE_DIR = "config/orchestration"


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def git(repo: Path, *args: str) -> bytes:
    return subprocess.check_output(
        ["git", "--no-replace-objects", "-C", str(repo), *args],
        env={
            **{k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
            "GIT_NO_LAZY_FETCH": "1",
        },
    )


def read(folder: Path, name: str) -> bytes | None:
    path = folder / name
    if path.is_symlink() or (path.exists() and not path.is_file()):
        raise ValueError(f"unexpected release path: {path}")
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        return None
    with os.fdopen(fd, "rb") as stream:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f"unexpected release file: {path}")
        return stream.read()


def atomic(path: Path, data: bytes) -> None:
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        stage = Path(tmp) / path.name
        stage.write_bytes(data)
        stage.chmod(0o600)
        os.replace(stage, path)


def project(selection: bytes | None, folder: Path) -> str:
    """Validate the selection and return its project key."""
    data = yaml.safe_load(selection or b"")
    if (
        not isinstance(data, dict)
        or data.get("schema_version") != 1
        or data.get("fleet") != "orchestration/fleet.yml"
        or data.get("core_team") != "orchestration/teams/core-team.yml"
        or not isinstance(data.get("project"), dict)
        or not isinstance(data["project"].get("key"), str)
        or not data["project"]["key"]
    ):
        raise ValueError(f"unexpected fleet selection: {folder}")
    return data["project"]["key"]


def source_documents(repo: Path, revision: str, source_dir: str = SOURCE_DIR) -> dict[str, bytes]:
    """Read regular file blobs from one commit's tree."""
    if any(
        not re.fullmatch(r"[A-Za-z0-9_.-]+", part) or part in {".", "..", ".git"}
        for part in source_dir.split("/")
    ):
        raise ValueError("Invalid project source folder")
    paths = {f"{source_dir}/{name}": name for name in FILES}
    entries = git(repo, "ls-tree", "-z", revision, "--", *paths)
    documents = {}
    for entry in entries.split(b"\0")[:-1]:
        metadata, path = entry.split(b"\t", 1)
        mode, _, blob = metadata.split()
        name = paths[path.decode()]
        if mode not in (b"100644", b"100755"):
            raise ValueError(f"unexpected source file: {name}")
        documents[name] = git(repo, "cat-file", "blob", blob.decode())
    for name in FILES:
        if name not in documents:
            raise ValueError(f"missing source file: {name}")
    return documents


def plan(
    repo: Path,
    revision: str,
    folders: list[Path],
    *,
    merged_source: bool = False,
    expected_project: str | None = None,
    source_dir: str = SOURCE_DIR,
    priorities: bytes | None = None,
    previous_priorities: tuple[str, ...] = (),
) -> list[tuple[Path, bytes | None, bytes]]:
    """Preflight the source and plan replacements of published bytes."""
    source = source_documents(repo, revision, source_dir)
    if priorities is not None:
        from .tracking import _FLEET, _priorities
        approved = {_FLEET: source["fleet.yml"]}
        _priorities(approved, priorities)
        source["fleet.yml"] = approved[_FLEET]
    tree = repo / source_dir
    source_project = project(source["orchestration.yml"], tree)
    if expected_project is not None and source_project != expected_project:
        raise ValueError(
            f"expected project {expected_project}, found {source_project} in release source"
        )
    selections = {folder: read(folder, "orchestration.yml") for folder in folders}
    for folder, selection in selections.items():
        if project(selection, folder) != source_project:
            raise ValueError(f"project differs: {folder}")
    changes = []
    for name in FILES:
        wanted = source[name]
        if not isinstance(yaml.safe_load(wanted), dict):
            raise ValueError(f"invalid fleet document: {name}")
        if not merged_source and read(tree, name) != wanted:
            raise ValueError(f"unpublished source: {name}")
        history = None
        for folder in folders:
            old = selections[folder] if name == "orchestration.yml" else read(folder, name)
            if old == wanted:
                continue
            installed = name == "fleet.yml" and old is not None and sha(old) in previous_priorities
            if old is not None and not installed:
                if history is None:
                    history = {
                        line.split()[0]
                        for line in git(
                            repo,
                            "rev-list",
                            "--objects",
                            revision,
                            "--",
                            f"{source_dir}/{name}",
                        ).splitlines()
                    }
                blob = subprocess.check_output(
                    ["git", "-C", str(repo), "hash-object", "--stdin"],
                    input=old,
                    env={k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
                ).strip()
                if blob not in history:
                    raise ValueError(f"unpublished local change: {folder / name}")
            changes.append((folder / name, old, wanted))
    return changes


def selected_target(path: Path) -> Path:
    data = read(path.parent, path.name)
    if data is None:
        raise ValueError("machine selector must be a regular file")
    value = data.decode().strip()
    target = Path(value)
    if not target.is_absolute() or len(value.splitlines()) != 1:
        raise ValueError("machine selector must name an absolute installation")
    if target.is_symlink():
        raise ValueError("machine selector must name a real installation")
    return target


def reconcile(
    repo: Path,
    targets: list[Path],
    apply: bool,
    *,
    expected_revision: str | None = None,
    selection_file: Path | None = None,
    merged_source: bool = False,
    expected_project: str | None = None,
    branch: str = "master",
    config_path: str = "config",
    priorities: bytes | None = None,
    previous_priorities: tuple[str, ...] = (),
) -> dict[str, object]:
    """Lock writers in path order, preflight every target, then publish or roll back."""
    if merged_source and not expected_revision:
        raise ValueError("--merged-source requires --expected-revision")
    repo = repo.resolve(strict=True)
    git(repo, "check-ref-format", "refs/heads/" + branch)
    tip = ("rev-parse", "--verify", "refs/remotes/origin/" + branch + "^{commit}")
    revision = git(repo, *tip).decode().strip()
    if expected_revision is not None and revision != expected_revision:
        raise ValueError(f"expected revision {expected_revision}, found {revision}")
    selected = selected_target(selection_file) if selection_file else None
    if selected:
        targets = [*targets, selected]
    selections: dict[Path, bytes] = {}

    def check_release() -> None:
        if git(repo, *tip).decode().strip() != revision:
            raise ValueError("release revision changed during reconciliation")
        if selection_file and selected_target(selection_file) != selected:
            raise ValueError("machine selector changed during reconciliation")
        for path, selection in selections.items():
            if read(path.parent, path.name) != selection:
                raise ValueError(f"installation selection changed: {path}")

    if not targets or any(target.is_symlink() for target in targets):
        raise ValueError("provide real installation folders")
    dirs = sorted({target.resolve(strict=True) / "orchestration" for target in targets})
    with contextlib.ExitStack() as stack:
        for folder in dirs:
            history_dir = folder.parent.parent / ".fleet-history"
            if (
                folder.is_symlink()
                or any(path.samefile(repo) for path in (folder, *folder.parents))
                or (history_dir.exists() and history_dir.samefile(repo))
            ):
                raise ValueError(f"not an installation: {folder}")
            fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            stack.callback(os.close, fd)
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            selection = read(folder, "orchestration.yml")
            if selection is None:
                raise ValueError(f"missing installation entry: {folder}")
            selections[folder / "orchestration.yml"] = selection
        changes = plan(
            repo,
            revision,
            dirs,
            merged_source=merged_source,
            expected_project=expected_project,
            source_dir=f"{config_path}/orchestration",
            priorities=priorities,
            previous_priorities=previous_priorities,
        )
        check_release()
        report = {
            "revision": revision,
            "apply": apply,
            "changes": [
                {
                    "path": str(path),
                    "before": sha(old) if old is not None else None,
                    "after": sha(new),
                }
                for path, old, new in changes
            ],
        }
        if not apply or not changes:
            return report
        written = []
        try:
            for path, old, new in changes:
                check_release()
                if old is not None:
                    backup = path.parent.parent.parent / ".fleet-history" / sha(old)
                    backup.parent.mkdir(mode=0o700, exist_ok=True)
                    if backup.parent.is_symlink():
                        raise ValueError("invalid history folder")
                    if not backup.exists():
                        atomic(backup, old)
                    if backup.is_symlink() or backup.read_bytes() != old:
                        raise ValueError("history mismatch")
                check_release()
                if read(path.parent, path.name) != old:
                    raise ValueError(f"concurrent update: {path}")
                written.append((path, old, new))
                atomic(path, new)
                if path in selections:
                    selections[path] = new
            if plan(
                repo,
                revision,
                dirs,
                merged_source=merged_source,
                expected_project=expected_project,
                source_dir=f"{config_path}/orchestration",
                priorities=priorities,
                previous_priorities=previous_priorities,
            ):
                raise ValueError("release verification failed")
            check_release()
        except BaseException:
            for path, old, new in reversed(written):
                if read(path.parent, path.name) == new:
                    if old is None:
                        path.unlink()
                    else:
                        atomic(path, old)
            raise
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--target", type=Path, action="append", default=[])
    parser.add_argument(
        "--selection-file",
        type=Path,
        help="Resolve the current machine selection on each release",
    )
    parser.add_argument("--expected-revision", help="Require this full origin/master commit ID")
    parser.add_argument(
        "--merged-source",
        action="store_true",
        help="Read the pinned commit without using checkout files",
    )
    parser.add_argument("--expected-project", help="Require this project key in source and targets")
    parser.add_argument("--branch", default="master")
    parser.add_argument("--apply", action="store_true")
    args = parser.parse_args()
    if not args.target and not args.selection_file:
        parser.error("provide --selection-file or --target")
    try:
        print(
            json.dumps(
                reconcile(
                    args.repo,
                    args.target,
                    args.apply,
                    expected_revision=args.expected_revision,
                    merged_source=args.merged_source,
                    expected_project=args.expected_project,
                    branch=args.branch,
                    selection_file=args.selection_file,
                ),
                indent=2,
            )
        )
    except (ValueError, OSError, subprocess.SubprocessError, yaml.YAMLError) as error:
        parser.error(str(error))

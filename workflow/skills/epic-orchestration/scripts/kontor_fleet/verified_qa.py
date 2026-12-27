"""Owner-pinned external instructions for supervised QA and ordinary audit.

The project checker chooses sources and creates the bundle. This module only
validates the portable layout, binds its exact paths, identities and bytes and
checks that the reviewed checkout is a clean linked checkout at the pinned
revision. It never executes bundle content or rewrites the brief.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import subprocess
from pathlib import Path

AUD_VERSION = "Verified AUD v1"
_VERSIONS = {"QA": "Verified QA v1", "AUD": AUD_VERSION}
_MAX_LINKS = 4096
_COMMIT = re.compile(r"[0-9a-f]{40}")
_DIGEST = re.compile(r"[0-9a-f]{64}")
_GIT_OVERRIDES = (
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
)
_ACTIVE_GIT = (
    "MERGE_HEAD",
    "REBASE_HEAD",
    "CHERRY_PICK_HEAD",
    "rebase-merge",
    "rebase-apply",
    "index.lock",
)


def _identity(info: os.stat_result) -> list[int]:
    return [
        info.st_dev,
        info.st_ino,
        info.st_mode,
        info.st_uid,
        info.st_nlink,
        info.st_size,
        info.st_mtime_ns,
        info.st_ctime_ns,
    ]


def _bundle_root(bundle: Path) -> tuple[Path, os.stat_result]:
    try:
        path = Path(bundle)
    except TypeError:
        raise ValueError("Verified QA bundle must be an owned real directory.") from None
    try:
        if not path.is_absolute():
            raise ValueError("Verified QA bundle must be an absolute canonical directory.")
        resolved = path.resolve(strict=True)
        info = path.lstat()
    except (OSError, RuntimeError):
        raise ValueError("Verified QA bundle must be a canonical existing directory.") from None
    if resolved != path or not stat.S_ISDIR(info.st_mode):
        raise ValueError("Verified QA bundle must be a canonical real directory.")
    if info.st_uid != os.geteuid() or info.st_mode & 0o022:
        raise ValueError("Verified QA bundle must be an owned real directory.")
    return path, info


def _checkout_root(cwd: Path) -> tuple[Path, os.stat_result]:
    try:
        path = Path(cwd)
    except TypeError:
        raise ValueError("Verified QA requires a canonical checkout.") from None
    try:
        if not path.is_absolute() or path.resolve(strict=True) != path:
            raise ValueError("Verified QA requires a canonical checkout.")
        info = path.lstat()
    except (OSError, RuntimeError):
        raise ValueError("Verified QA requires a canonical checkout.") from None
    if not stat.S_ISDIR(info.st_mode):
        raise ValueError("Verified QA requires a canonical checkout directory.")
    return path, info


def _read_fd(fd: int, expected: os.stat_result, *, limit: int | None = None) -> bytes:
    chunks = []
    total = 0
    while True:
        block = os.read(fd, 65536)
        if not block:
            break
        total += len(block)
        if limit is not None and total > limit:
            raise ValueError("Verified QA file exceeds its bound.")
        chunks.append(block)
    if total != expected.st_size:
        raise ValueError("Verified QA file changed while reading.")
    return b"".join(chunks)


def _hash_file(path: Path) -> tuple[os.stat_result, int, str]:
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    try:
        before = path.lstat()
        if not stat.S_ISREG(before.st_mode):
            raise ValueError("Verified QA link target must be a regular file.")
        fd = os.open(path, flags)
    except OSError:
        raise ValueError("Verified QA link target cannot be read.") from None
    try:
        after = os.fstat(fd)
        if _identity(after) != _identity(before):
            raise ValueError("Verified QA link target changed.")
        digest = hashlib.sha256()
        total = 0
        while True:
            block = os.read(fd, 65536)
            if not block:
                break
            total += len(block)
            digest.update(block)
        if total != after.st_size or _identity(os.fstat(fd)) != _identity(before):
            raise ValueError("Verified QA link target changed.")
    finally:
        os.close(fd)
    try:
        if _identity(path.lstat()) != _identity(before):
            raise ValueError("Verified QA link target changed.")
    except OSError:
        raise ValueError("Verified QA link target changed.") from None
    return before, total, digest.hexdigest()


def _read_registration(path: Path) -> bytes:
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    try:
        before = path.lstat()
        if not stat.S_ISREG(before.st_mode):
            raise ValueError("Linked checkout registration is not a regular file.")
        fd = os.open(path, flags)
    except (OSError, ValueError):
        raise ValueError("Linked checkout registration is missing or malformed.") from None
    try:
        opened = os.fstat(fd)
        if _identity(opened) != _identity(before):
            raise ValueError("Linked checkout registration changed.")
        raw = _read_fd(fd, opened, limit=65536)
        if _identity(os.fstat(fd)) != _identity(before):
            raise ValueError("Linked checkout registration changed.")
    finally:
        os.close(fd)
    try:
        if _identity(path.lstat()) != _identity(before):
            raise ValueError("Linked checkout registration changed.")
    except OSError:
        raise ValueError("Linked checkout registration changed.") from None
    return raw


def _registered_path(raw: bytes, prefix: str = "") -> str:
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise ValueError("Linked checkout registration is malformed.") from None
    if (
        not text.endswith("\n")
        or "\n" in text[:-1]
        or "\r" in text
        or "\0" in text
    ):
        raise ValueError("Linked checkout registration is malformed.")
    line = text[:-1]
    if prefix:
        if not line.startswith(prefix):
            raise ValueError("Linked checkout registration is malformed.")
        line = line[len(prefix) :]
    if not line or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in line):
        raise ValueError("Linked checkout registration is malformed.")
    return line


def _reference(name: str) -> re.Pattern[str]:
    return re.compile(
        r"(?<![A-Za-z0-9_./-])links/" + re.escape(name) + r"(?![0-9A-Za-z_-])"
    )


def _version(role: str) -> str:
    if not isinstance(role, str) or role not in _VERSIONS:
        raise ValueError("Unknown instruction role.")
    return _VERSIONS[role]


def bundle_role(place: dict) -> str | None:
    """Identify the bundle family even when one of its fields is missing."""
    qa = "qa_bundle" in place or "qa_digest" in place
    aud = "aud_bundle" in place or "aud_digest" in place
    if (qa and aud) or ((qa or aud) and "instruction_digest" in place):
        raise ValueError("Cannot combine instruction pins.")
    if qa:
        return "QA"
    return "AUD" if aud else None


def _pin_record(bundle: Path, cwd: Path, commit: str, *, role: str = "QA") -> dict:
    version = _version(role)
    document = f"{role}.md"
    if not isinstance(commit, str) or not _COMMIT.fullmatch(commit):
        raise ValueError("Verified QA requires an exact lowercase commit.")
    if any(name in os.environ for name in _GIT_OVERRIDES):
        raise ValueError("Inherited Git checkout override.")
    bundle_path, bundle_info = _bundle_root(bundle)
    checkout, _ = _checkout_root(cwd)
    if (
        bundle_path == checkout
        or bundle_path.is_relative_to(checkout)
        or checkout.is_relative_to(bundle_path)
    ):
        raise ValueError("Verified QA bundle must be outside the checkout.")

    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    directory_flags = flags | os.O_DIRECTORY
    try:
        root_fd = os.open(bundle_path, directory_flags)
    except OSError:
        raise ValueError("Verified QA bundle cannot be opened.") from None
    try:
        if _identity(os.fstat(root_fd)) != _identity(bundle_info):
            raise ValueError("Verified QA bundle changed.")
        with os.scandir(root_fd) as entries:
            names = sorted(entry.name for entry in entries)
        if names != [document, "links"]:
            raise ValueError(f"Verified {role} bundle must contain only {document} and links.")
        qa_info = os.stat(document, dir_fd=root_fd, follow_symlinks=False)
        if (
            not stat.S_ISREG(qa_info.st_mode)
            or qa_info.st_uid != os.geteuid()
            or qa_info.st_nlink != 1
            or qa_info.st_mode & 0o022
            or qa_info.st_mode & 0o111
        ):
            raise ValueError(f"Verified {role} {document} must be an owned regular file.")
        try:
            qa_fd = os.open(document, flags, dir_fd=root_fd)
        except OSError:
            raise ValueError(f"Verified {role} {document} cannot be opened.") from None
        try:
            opened = os.fstat(qa_fd)
            if _identity(opened) != _identity(qa_info):
                raise ValueError(f"Verified {role} {document} changed.")
            raw = _read_fd(qa_fd, opened)
            if _identity(os.fstat(qa_fd)) != _identity(qa_info):
                raise ValueError(f"Verified {role} {document} changed.")
        finally:
            os.close(qa_fd)
        if _identity(os.stat(document, dir_fd=root_fd, follow_symlinks=False)) != _identity(
            qa_info
        ):
            raise ValueError(f"Verified {role} {document} changed.")
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            raise ValueError(f"Verified {role} {document} must be UTF-8.") from None
        header = f"{version}\nCheckout: {checkout}\nCommit: {commit}\n"
        if not text.startswith(header):
            raise ValueError(f"Verified {role} {document} header does not match the checkout.")
        if not text[len(header) :].strip():
            raise ValueError(f"Verified {role} {document} needs instruction text.")

        links_info = os.stat("links", dir_fd=root_fd, follow_symlinks=False)
        if (
            not stat.S_ISDIR(links_info.st_mode)
            or links_info.st_uid != os.geteuid()
            or links_info.st_mode & 0o022
        ):
            raise ValueError("Verified QA links must be an owned real directory.")
        try:
            links_fd = os.open("links", directory_flags, dir_fd=root_fd)
        except OSError:
            raise ValueError("Verified QA links cannot be opened.") from None
        try:
            if _identity(os.fstat(links_fd)) != _identity(links_info):
                raise ValueError("Verified QA links changed.")
            with os.scandir(links_fd) as entries:
                link_names = sorted(entry.name for entry in entries)
            if not 1 <= len(link_names) <= _MAX_LINKS:
                raise ValueError("Verified QA links must contain 1 to 4096 entries.")
            if link_names != [f"{index:04d}" for index in range(1, len(link_names) + 1)]:
                raise ValueError("Verified QA links must be contiguous flat names.")
            links_path = bundle_path / "links"
            records = []
            for name in link_names:
                link_info = os.stat(name, dir_fd=links_fd, follow_symlinks=False)
                if (
                    not stat.S_ISLNK(link_info.st_mode)
                    or link_info.st_uid != os.geteuid()
                ):
                    raise ValueError("Verified QA links must be owned flat symlinks.")
                try:
                    target_text = os.readlink(name, dir_fd=links_fd)
                except OSError:
                    raise ValueError("Verified QA link cannot be read.") from None
                if (
                    os.path.isabs(target_text)
                    or not target_text
                    or "\0" in target_text
                ):
                    raise ValueError("Verified QA links must be relative.")
                lexical = os.path.normpath(os.path.join(str(links_path), target_text))
                try:
                    target = (links_path / target_text).resolve(strict=True)
                except (OSError, RuntimeError):
                    raise ValueError("Verified QA link target is missing.") from None
                if (
                    str(target) != lexical
                    or target.resolve(strict=True) != target
                    or target_text != os.path.relpath(target, links_path)
                ):
                    raise ValueError("Verified QA links must be direct canonical paths.")
                if target.is_relative_to(bundle_path):
                    raise ValueError("Verified QA link targets must be outside the bundle.")
                target_info, target_size, target_sha = _hash_file(target)
                if _identity(os.stat(name, dir_fd=links_fd, follow_symlinks=False)) != _identity(
                    link_info
                ):
                    raise ValueError("Verified QA link changed.")
                if not _reference(name).search(text):
                    raise ValueError(f"Verified {role} {document} must reference every link.")
                records.append(
                    {
                        "name": name,
                        "path": str(links_path / name),
                        "identity": _identity(link_info),
                        "text": target_text,
                        "target": {
                            "path": str(target),
                            "identity": _identity(target_info),
                            "bytes": target_size,
                            "sha256": target_sha,
                        },
                    }
                )
            references = set(
                re.findall(
                    r"(?<![A-Za-z0-9_./-])links/([0-9]{4})(?![0-9A-Za-z_-])",
                    text,
                )
            )
            if references != set(link_names):
                raise ValueError(f"Verified {role} {document} references do not match the links.")
            if _identity(os.fstat(links_fd)) != _identity(links_info):
                raise ValueError("Verified QA links changed.")
        finally:
            os.close(links_fd)
        if _identity(os.stat("links", dir_fd=root_fd, follow_symlinks=False)) != _identity(
            links_info
        ):
            raise ValueError("Verified QA links changed.")
        if _identity(os.fstat(root_fd)) != _identity(bundle_info):
            raise ValueError("Verified QA bundle changed.")
    finally:
        os.close(root_fd)
    try:
        if _identity(bundle_path.lstat()) != _identity(bundle_info):
            raise ValueError("Verified QA bundle changed.")
    except OSError:
        raise ValueError("Verified QA bundle changed.") from None
    return {
        "version": version,
        "bundle": {"path": str(bundle_path), "identity": _identity(bundle_info)},
        "checkout": str(checkout),
        "commit": commit,
        role.lower(): {
            "path": str(bundle_path / document),
            "identity": _identity(qa_info),
            "bytes": len(raw),
            "sha256": hashlib.sha256(raw).hexdigest(),
        },
        "links": {
            "path": str(bundle_path / "links"),
            "identity": _identity(links_info),
            "entries": records,
        },
    }


def pin(bundle: Path, cwd: Path, commit: str, *, role: str = "QA") -> str:
    """Return the owner-pinned SHA-256 of one role-specific bundle."""
    record = _pin_record(bundle, cwd, commit, role=role)
    encoded = json.dumps(
        record, sort_keys=True, separators=(",", ":"), ensure_ascii=True
    ).encode()
    return hashlib.sha256(encoded).hexdigest()


def directive(bundle: Path, digest: str, *, role: str = "QA") -> str:
    """Return the exact final brief line that identifies the pinned bundle."""
    _version(role)
    document = f"{role}.md"
    if not isinstance(digest, str) or not _DIGEST.fullmatch(digest):
        raise ValueError("Verified QA requires a lowercase SHA-256 digest.")
    try:
        path = Path(bundle)
    except TypeError:
        raise ValueError("Verified QA requires an absolute canonical directory.") from None
    if any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in str(path)):
        raise ValueError("Verified QA directive paths cannot contain control characters.")
    try:
        if not path.is_absolute() or path.resolve(strict=False) != path:
            raise ValueError("Verified QA requires an absolute canonical directory.")
    except (OSError, RuntimeError):
        raise ValueError("Verified QA requires an absolute canonical directory.") from None
    if path.exists() or path.is_symlink():
        path, _ = _bundle_root(path)
    return (
        f"Verified {role}: before reviewing, read {path / document} and its linked "
        f"instructions; review is read-only; {role.lower()}_digest {digest}."
    )


def require_pin(place: dict) -> str:
    """Require the exact owner-supplied bundle and pin from a placement."""
    role = bundle_role(place)
    if role is None:
        raise ValueError("Missing instruction bundle.")
    prefix = role.lower()
    bundle = place.get(f"{prefix}_bundle")
    digest = place.get(f"{prefix}_digest")
    cwd = place.get("cwd")
    commit = place.get("commit")
    if (
        not isinstance(bundle, str)
        or not isinstance(digest, str)
        or not isinstance(cwd, str)
        or not isinstance(commit, str)
    ):
        raise ValueError(f"Verified {role} requires flat {prefix}_bundle and {prefix}_digest strings.")
    if not _DIGEST.fullmatch(digest):
        raise ValueError(f"Verified {role} requires a lowercase SHA-256 {prefix}_digest.")
    actual = pin(Path(bundle), Path(cwd), commit, role=role)
    if actual != digest:
        raise ValueError(f"Verified {role} bundle does not match its owner pin.")
    return actual


def checkout(cwd: Path, commit: str, timeout: float = 15) -> None:
    """Require a genuine linked checkout clean at the exact original revision."""
    if not isinstance(commit, str) or not _COMMIT.fullmatch(commit):
        raise ValueError("Verified QA requires an exact lowercase commit.")
    if any(name in os.environ for name in _GIT_OVERRIDES):
        raise ValueError("Inherited Git checkout override.")
    root, _ = _checkout_root(Path(cwd))

    def git(*args: str) -> bytes:
        try:
            return subprocess.check_output(
                ["git", "--no-optional-locks", "-C", str(root), *args],
                timeout=timeout,
                stderr=subprocess.DEVNULL,
            )
        except subprocess.TimeoutExpired:
            raise ValueError("Checkout read timed out.") from None
        except (OSError, subprocess.SubprocessError):
            raise ValueError("Cannot read the owned checkout.") from None

    dot = root / ".git"
    try:
        info = dot.lstat()
    except OSError:
        raise ValueError("Checkout or branch changed.") from None
    if not stat.S_ISREG(info.st_mode):
        raise ValueError("Checkout or branch changed.")
    marker = _registered_path(_read_registration(dot), "gitdir: ")
    try:
        marker_target = Path(marker)
        if (
            not marker_target.is_absolute()
            or Path(os.path.normpath(str(marker_target))) != marker_target
            or not stat.S_ISDIR(marker_target.lstat().st_mode)
            or marker_target.resolve(strict=True) != marker_target
        ):
            raise ValueError
    except (OSError, RuntimeError, ValueError):
        raise ValueError("Linked checkout registration is malformed.") from None
    location = (
        git("rev-parse", "--show-toplevel", "--absolute-git-dir", "--abbrev-ref", "HEAD")
        .decode()
        .splitlines()
    )
    if (
        len(location) != 3
        or location[0] != str(root)
        or location[2] == "HEAD"
    ):
        raise ValueError("Checkout or branch changed.")
    git_dir = Path(location[1])
    try:
        admin_info = git_dir.lstat()
        common_lines = (
            git("rev-parse", "--path-format=absolute", "--git-common-dir")
            .decode()
            .splitlines()
        )
        if len(common_lines) != 1 or not common_lines[0]:
            raise ValueError
        common = Path(common_lines[0])
        common_info = common.lstat()
        if (
            not git_dir.is_absolute()
            or git_dir.resolve(strict=True) != git_dir
            or not stat.S_ISDIR(admin_info.st_mode)
            or not common.is_absolute()
            or common.resolve(strict=True) != common
            or not stat.S_ISDIR(common_info.st_mode)
            or git_dir.parent != common / "worktrees"
            or marker_target != git_dir
        ):
            raise ValueError
    except (OSError, RuntimeError, ValueError):
        raise ValueError("Checkout or branch changed.") from None
    if _registered_path(_read_registration(git_dir / "gitdir")) != str(dot):
        raise ValueError("Linked checkout registration is malformed.")
    head = git("rev-parse", "HEAD").strip().decode()
    if head != commit:
        raise ValueError("Checkout or branch changed.")
    if any(os.path.lexists(git_dir / name) for name in _ACTIVE_GIT):
        raise ValueError("Active Git operation.")
    entries = git("ls-files", "-v", "-z")
    for row in entries.split(b"\0"):
        if row and row[:2] != b"H ":
            raise ValueError("Hidden or unresolved index entries are not allowed.")
    ignored = git(
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
        "--",
        "AGENTS.md",
        "AGENTS.override.md",
        "AGENTS.local.md",
        "CLAUDE.md",
        "CLAUDE.local.md",
        ":(glob)**/AGENTS.md",
        ":(glob)**/AGENTS.override.md",
        ":(glob)**/AGENTS.local.md",
        ":(glob)**/CLAUDE.md",
        ":(glob)**/CLAUDE.local.md",
        ".agents",
        ".claude",
        ".cursor",
        ".github",
    )
    if ignored:
        raise ValueError("Ignored native instruction entries are not allowed.")
    status = git(
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=none",
    )
    if status:
        raise ValueError("Checkout is not clean.")
    if git("rev-parse", "HEAD").strip().decode() != commit:
        raise ValueError("Checkout or branch changed.")

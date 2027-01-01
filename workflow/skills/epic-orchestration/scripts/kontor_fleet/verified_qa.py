"""Owner-pinned external instructions for supervised QA, audit and SWE writers.

The project checker chooses sources and creates the bundle. This module only
validates the portable layout, binds its exact paths, identities and bytes and
checks that the reviewed checkout is a clean linked checkout at the pinned
revision. SWE writers use the separate writer checkout check for preserved
progress during same-goal resumption. It never executes bundle content or
rewrites the brief.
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
SWE_VERSION = "Verified SWE v1"
LSA_VERSION = "Verified LSA v1"
_VERSIONS = {"LSA": LSA_VERSION, "QA": "Verified QA v1", "AUD": AUD_VERSION, "SWE": SWE_VERSION}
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
    families = [
        role
        for role in _VERSIONS
        if f"{role.lower()}_bundle" in place or f"{role.lower()}_digest" in place
    ]
    if len(families) > 1 or (families and "instruction_digest" in place):
        raise ValueError("Cannot combine instruction pins.")
    return families[0] if families else None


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
    if role == "SWE":
        return (
            f"Verified SWE: before task work, read {path / document} and its linked "
            "instructions; the bundle is read-only guidance and grants no permissions; "
            "preserve existing writer changes and do not edit pinned instruction files; "
            f"swe_digest {digest}."
        )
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


_WRITER_DIRS = {".agents", ".claude", ".cursor", ".asma", ".dsh", ".codex", ".opencode", ".gemini"}
_WRITER_NAMES = {
    "agents.md", "agents.override.md", "agents.local.md", "claude.md",
    "claude.local.md", "gemini.md", "opencode.json", "opencode.jsonc", ".mcp.json",
}
_GITHUB_INPUTS = {
    "instructions", "rules", "agents", "prompts", "skills", "hooks", "chatmodes",
    "copilot-instructions.md",
    "agent-policy-routing.md", "agentic-config.lock.json", "scripts/check-agentic-config.py",
}


# Git must enumerate every guarded input even when a project ignores it.
_SWE_GUARDED_DIRS = _WRITER_DIRS | {".github", ".vscode"}
_SWE_IGNORED_SPECS = tuple(
    dict.fromkeys(
        [
            *sorted(_WRITER_NAMES),
            *sorted(_SWE_GUARDED_DIRS),
            *[f":(glob,icase)**/{name}" for name in sorted(_WRITER_NAMES)],
            *[f":(glob,icase)**/{name}" for name in sorted(_SWE_GUARDED_DIRS)],
            *[f":(glob,icase)**/{name}/**" for name in sorted(_SWE_GUARDED_DIRS)],
        ]
    )
)
_SWE_METADATA_KEYS = frozenset(
    {
        "Checkout",
        "Commit",
        "Workspace",
        "Workspace-Commit",
        "Layout",
        "Instruction-Baseline-Commit",
        "Materialization-Source-Commit",
        "Manifest-SHA256",
        "Workspace-Guidance-Digest",
        "Module-Guidance-Digest",
    }
)
_SWE_REQUIRED_METADATA = (
    "Workspace",
    "Workspace-Commit",
    "Layout",
    "Workspace-Guidance-Digest",
    "Module-Guidance-Digest",
)
_SWE_LINK_LINE = re.compile(
    r"^- links/(\d{4}): (.*) \(sha256 ([0-9a-f]{64})\)$"
)
_SWE_SCOPE_LINE = re.compile(r"^## (Workspace|Project) instruction sources \((.*)\)$")


def _swe_instruction_path(relative: str) -> bool:
    parts = relative.replace("\\", "/").casefold().split("/")
    if any(part in {"", ".", ".."} for part in parts):
        return True
    if parts[-1] in _WRITER_NAMES or any(part in _WRITER_DIRS for part in parts):
        return True
    for index, part in enumerate(parts):
        if part == ".vscode" and parts[index + 1:] in ([], ["mcp.json"]):
            return True
        if part == ".github":
            tail = parts[index + 1:]
            if not tail or tail[0] in _GITHUB_INPUTS or "/".join(tail) in _GITHUB_INPUTS:
                return True
    return False


def _instruction_sibling(relative: str, raw: bytes) -> str:
    """Only a direct Markdown file in the same directory can be an alias."""
    name = raw.decode("utf-8")
    if (not relative.endswith(".md") or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*[.]md", name)
            or name.casefold() in _WRITER_NAMES):
        raise ValueError(f"Unsupported instruction symlink: {relative}")
    return relative.rpartition("/")[0] + "/" + name if "/" in relative else name


def _ignored_override(relative: str) -> bool:
    # Private evidence is inert, but an instruction file inside it is not.
    # Only ignored dependency content outside project instruction folders is inert.
    path = relative.removeprefix(".asma/local/")
    parts = path.split("/")
    if "node_modules" in parts[:-1]:
        prefix = parts[:parts.index("node_modules")]
        if not prefix or not _swe_instruction_path("/".join(prefix)):
            return False
    return _swe_instruction_path(path)


def _swe_metadata_lines(text: str) -> tuple[dict[str, str], int]:
    result: dict[str, str] = {}
    lines = text.splitlines()
    index = 1
    while index < len(lines) and lines[index]:
        key, sep, value = lines[index].partition(": ")
        if (
            not sep
            or key not in _SWE_METADATA_KEYS
            or key in result
            or not value.strip()
            or value.strip() != value
            or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in value)
        ):
            raise ValueError("Verified SWE SWE.md metadata is malformed.")
        result[key] = value
        index += 1
    if index >= len(lines) or lines[index] != "":
        raise ValueError("Verified SWE SWE.md metadata is incomplete.")
    for key in _SWE_REQUIRED_METADATA:
        if key not in result:
            raise ValueError("Verified SWE SWE.md metadata is incomplete.")
    return result, index + 1


def _swe_git(root: Path, *args: str, timeout: float = 15) -> bytes:
    if any(name in os.environ for name in _GIT_OVERRIDES):
        raise ValueError("Inherited Git checkout override.")
    try:
        return subprocess.check_output(
            ["git", "--no-optional-locks", "--no-replace-objects", "-c", "core.fsmonitor=false",
             "-c", "core.untrackedCache=false", "-c", "core.hooksPath=/dev/null", "-C", str(root), *args],
            env={**os.environ, "GIT_GRAFT_FILE": os.devnull},
            timeout=timeout,
            stderr=subprocess.DEVNULL,
        )
    except subprocess.TimeoutExpired:
        raise ValueError("Checkout read timed out.") from None
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Cannot read the owned checkout.") from None


def _swe_git_ok(root: Path, *args: str, timeout: float = 15) -> bool:
    if any(name in os.environ for name in _GIT_OVERRIDES):
        raise ValueError("Inherited Git checkout override.")
    try:
        result = subprocess.run(
            ["git", "--no-optional-locks", "--no-replace-objects", "-c", "core.fsmonitor=false",
             "-c", "core.untrackedCache=false", "-c", "core.hooksPath=/dev/null", "-C", str(root), *args],
            env={**os.environ, "GIT_GRAFT_FILE": os.devnull},
            timeout=timeout,
            capture_output=True,
            check=False,
        )
    except subprocess.TimeoutExpired:
        raise ValueError("Checkout read timed out.") from None
    except OSError:
        raise ValueError("Cannot read the owned checkout.") from None
    return result.returncode == 0


def _swe_workspace_clean(workspace: Path, timeout: float) -> None:
    if _swe_git(workspace, "rev-parse", "--show-toplevel").decode().strip() != str(workspace):
        raise ValueError("Verified SWE workspace root changed.")
    git_dir = Path(_swe_git(workspace, "rev-parse", "--absolute-git-dir").decode().strip())
    if not git_dir.is_absolute() or not git_dir.is_dir():
        raise ValueError("Verified SWE workspace Git directory is invalid.")
    if any(
        os.path.lexists(git_dir / name)
        for name in (
            "MERGE_HEAD",
            "REBASE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "sequencer",
            "rebase-merge",
            "rebase-apply",
            "index.lock",
        )
    ):
        raise ValueError("Active Git operation.")
    entries = _swe_git(workspace, "ls-files", "-v", "-z", timeout=timeout)
    for row in entries.split(b"\0"):
        if row and row[:2] != b"H ":
            raise ValueError("Hidden or unresolved index entries are not allowed.")
    status = _swe_git(
        workspace,
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=none",
        timeout=timeout,
    )
    if status:
        raise ValueError("Verified SWE workspace is not clean.")
    ignored = _swe_git(
        workspace,
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
        "--",
        *_SWE_IGNORED_SPECS,
        timeout=timeout,
    )
    if any(_ignored_override(raw.decode()) for raw in ignored.split(b"\0") if raw):
        raise ValueError("Verified SWE workspace has ignored instruction overrides.")


def _swe_workspace(
    workspace_text: str,
    workspace_commit: str,
    source_commit: str | None,
    layout: str,
    timeout: float,
) -> Path:
    if not isinstance(workspace_commit, str) or not _COMMIT.fullmatch(workspace_commit):
        raise ValueError("Verified SWE requires an exact workspace commit.")
    try:
        workspace = Path(workspace_text)
        if (
            not workspace.is_absolute()
            or workspace.resolve(strict=True) != workspace
            or not stat.S_ISDIR(workspace.lstat().st_mode)
        ):
            raise ValueError
    except (OSError, RuntimeError, ValueError):
        raise ValueError("Verified SWE requires a canonical workspace checkout.") from None
    if _swe_git(workspace, "rev-parse", "HEAD").decode().strip() != workspace_commit:
        raise ValueError("Verified SWE workspace commit changed.")
    _swe_workspace_clean(workspace, timeout)
    if layout == "materialized":
        if not isinstance(source_commit, str) or not _COMMIT.fullmatch(source_commit):
            raise ValueError("Verified SWE materialized workspace needs source provenance.")
        resolved = _swe_git(
            workspace, "rev-parse", "--verify", source_commit + "^{commit}", timeout=timeout
        ).decode().strip()
        if resolved != source_commit:
            raise ValueError("Verified SWE workspace source provenance changed.")
        if not _swe_git_ok(
            workspace,
            "merge-base",
            "--is-ancestor",
            source_commit,
            workspace_commit,
            timeout=timeout,
        ):
            raise ValueError("Verified SWE workspace source provenance changed.")
    elif source_commit is not None:
        raise ValueError("Tracked SWE layout cannot bind materialization provenance.")
    return workspace


def swe_metadata(bundle: Path, cwd: Path, commit: str, digest: str | None = None, *,
                 resume: bool = False, role: str = "SWE", repair: dict | None = None) -> dict[str, str]:
    """Check both pinned instruction trees for a writer or a read-only architect."""
    if role not in ("SWE", "LSA") or (role == "LSA" and resume):
        raise ValueError("Unsupported instruction role or writer resume.")
    document = f"{role}.md"
    version = _version(role)
    actual = pin(Path(bundle), Path(cwd), commit, role=role)
    if digest is not None and actual != digest:
        raise ValueError(f"Verified {role} bundle does not match its owner pin.")
    bundle_path, bundle_info = _bundle_root(Path(bundle))
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    try:
        root_fd = os.open(bundle_path, flags | os.O_DIRECTORY)
    except OSError:
        raise ValueError(f"Verified {role} bundle cannot be opened.") from None
    try:
        if _identity(os.fstat(root_fd)) != _identity(bundle_info):
            raise ValueError(f"Verified {role} bundle changed.")
        info = os.stat(document, dir_fd=root_fd, follow_symlinks=False)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid():
            raise ValueError(f"Verified {role} {document} must be an owned regular file.")
        try:
            fd = os.open(document, flags, dir_fd=root_fd)
        except OSError:
            raise ValueError(f"Verified {role} {document} cannot be opened.") from None
        try:
            opened = os.fstat(fd)
            if _identity(opened) != _identity(info):
                raise ValueError(f"Verified {role} {document} changed.")
            raw = _read_fd(fd, opened)
            if _identity(os.fstat(fd)) != _identity(info):
                raise ValueError(f"Verified {role} {document} changed.")
        finally:
            os.close(fd)
        if _identity(os.stat(document, dir_fd=root_fd, follow_symlinks=False)) != _identity(info):
            raise ValueError(f"Verified {role} {document} changed.")
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            raise ValueError(f"Verified {role} {document} must be UTF-8.") from None
    finally:
        os.close(root_fd)
    lines = text.splitlines()
    if len(lines) < 3 or lines[0] != version:
        raise ValueError(f"Verified {role} {document} header does not match the checkout.")
    metadata, body_start = _swe_metadata_lines(text)
    if (
        metadata.get("Checkout") != str(Path(cwd))
        or metadata.get("Commit") != commit
        or not text.startswith(
            f"{version}\nCheckout: {Path(cwd)}\nCommit: {commit}\n"
        )
    ):
        raise ValueError(f"Verified {role} {document} header does not match the checkout.")
    if metadata["Layout"] not in ("tracked", "materialized"):
        raise ValueError(f"Verified {role} {document} layout is invalid.")
    source_commit = metadata.get("Materialization-Source-Commit")
    manifest = metadata.get("Manifest-SHA256")
    if metadata["Layout"] == "materialized":
        if (
            not isinstance(source_commit, str)
            or not _COMMIT.fullmatch(source_commit)
            or not isinstance(manifest, str)
            or not _DIGEST.fullmatch(manifest)
        ):
            raise ValueError(f"Verified {role} materialized bundle metadata is incomplete.")
    elif source_commit is not None or manifest is not None:
        raise ValueError("Tracked SWE bundle cannot bind materialization metadata.")
    for key in ("Workspace-Guidance-Digest", "Module-Guidance-Digest"):
        if not _DIGEST.fullmatch(metadata[key]):
            raise ValueError(f"Verified {role} guidance digest is invalid.")
    baseline = metadata.get("Instruction-Baseline-Commit")
    if role == "LSA" and baseline is not None:
        raise ValueError("A plan challenge must use the exact current commit.")
    if baseline is not None and not _COMMIT.fullmatch(baseline):
        raise ValueError(f"Verified {role} instruction baseline is invalid.")
    workspace = _swe_workspace(
        metadata["Workspace"],
        metadata["Workspace-Commit"],
        source_commit,
        metadata["Layout"],
        timeout=15,
    )
    checkout_path, _ = _checkout_root(Path(cwd))
    if workspace == checkout_path:
        raise ValueError(f"Verified {role} workspace and target must differ.")
    head = _swe_git(checkout_path, "rev-parse", "HEAD").decode().strip()
    if head != commit:
        if not resume:
            raise ValueError(f"Verified {role} target checkout is not at the pinned commit.")
        writer_checkout(checkout_path, commit, allow_work_changes=True,
                        baseline=metadata.get("Instruction-Baseline-Commit") or commit, repair=repair)
    manifest_ref = f"{commit}:.github/agentic-config.lock.json"
    has_manifest = _swe_git_ok(checkout_path, "cat-file", "-e", manifest_ref)
    if (metadata["Layout"] == "materialized") != has_manifest:
        raise ValueError(f"Verified {role} layout does not match the target checkout.")
    if has_manifest:
        data = _swe_git(checkout_path, "cat-file", "blob", manifest_ref)
        if hashlib.sha256(data).hexdigest() != manifest:
            raise ValueError(f"Verified {role} manifest does not match the pinned commit.")
    links = bundle_path / "links"
    try:
        names = sorted(entry.name for entry in os.scandir(links))
    except OSError:
        raise ValueError(f"Verified {role} links cannot be opened.") from None
    if names != [f"{index:04d}" for index in range(1, len(names) + 1)]:
        raise ValueError(f"Verified {role} links must be contiguous flat names.")
    targets: dict[str, tuple[Path, str]] = {}
    for name in names:
        try:
            link = links / name
            target_text = os.readlink(link)
            target = link.resolve(strict=True)
        except (OSError, RuntimeError):
            raise ValueError(f"Verified {role} link target is missing.") from None
        if os.path.isabs(target_text) or target.resolve(strict=True) != target:
            raise ValueError(f"Verified {role} link target is invalid.")
        if not (
            target.is_relative_to(workspace) or target.is_relative_to(checkout_path)
        ):
            raise ValueError(f"Verified {role} link target escaped the bound checkouts.")
        if ".git" in target.parts:
            raise ValueError(f"Verified {role} link target cannot use Git metadata.")
        target_info, _, target_sha = _hash_file(target)
        if not stat.S_ISREG(target_info.st_mode) or target_info.st_mode & 0o111:
            raise ValueError(f"Verified {role} link target must be a non-executable regular file.")
        targets[name] = (target, target_sha)
    scopes = {"Workspace": workspace, "Project": checkout_path}
    seen_links: set[str] = set()
    linked_scopes: set[str] = set()
    seen_scopes: set[str] = set()
    current_scope: str | None = None
    for line in lines[body_start:]:
        scope = _SWE_SCOPE_LINE.fullmatch(line)
        if scope:
            kind, label = scope.groups()
            if kind in seen_scopes or label != str(scopes[kind]):
                raise ValueError(f"Verified {role} instruction scope is invalid.")
            seen_scopes.add(kind)
            current_scope = kind
            continue
        bullet = _SWE_LINK_LINE.fullmatch(line)
        if not bullet:
            if "links/" in line:
                raise ValueError(f"Verified {role} link reference is malformed.")
            continue
        name, relative, listed_sha = bullet.groups()
        if (
            name not in targets
            or name in seen_links
            or current_scope is None
            or not relative
            or relative.startswith("/")
            or "\\" in relative
            or ".." in relative.split("/")
            or listed_sha != targets[name][1]
        ):
            raise ValueError(f"Verified {role} link entry does not match its target.")
        root = scopes[current_scope]
        target, _ = targets[name]
        try:
            source = root.joinpath(*relative.split("/"))
            if not target.is_relative_to(root) or source.resolve(strict=True) != target:
                raise ValueError
        except (OSError, RuntimeError, ValueError):
            raise ValueError(f"Verified {role} link entry does not match its checkout.") from None
        seen_links.add(name)
        linked_scopes.add(current_scope)
    if seen_links != set(names) or linked_scopes != set(scopes):
        raise ValueError(f"Verified {role} links do not match the recorded guidance.")
    return metadata


class _InstructionDrift(ValueError):
    """Only this refusal can be checked against an approved integration."""


def writer_checkout(
    cwd: Path,
    commit: str,
    timeout: float = 15,
    *,
    allow_work_changes: bool = False,
    baseline: str | None = None,
    integrated_base: str | None = None,
    generated: dict[str, str] | None = None,
    repair: dict | None = None,
) -> dict[str, str]:
    """Validate the SWE writer's linked checkout and instruction custody.

    Strict mode requires a clean exact commit. Same-goal resumption
    (allow_work_changes) permits regular non-instruction writer changes and
    descendant commits. Committed instruction changes before a correction
    require a separate, exact integration proof. Later changes and every
    instruction change in the index and worktree remain forbidden.
    """
    if not isinstance(commit, str) or not _COMMIT.fullmatch(commit):
        raise ValueError("Verified SWE requires an exact lowercase commit.")
    base = commit if baseline is None else baseline
    if not isinstance(base, str) or not _COMMIT.fullmatch(base):
        raise ValueError("Verified SWE requires an exact baseline commit.")
    if any(name in os.environ for name in _GIT_OVERRIDES):
        raise ValueError("Inherited Git checkout override.")
    root, _ = _checkout_root(Path(cwd))

    def git(*args: str) -> bytes:
        return _swe_git(root, *args, timeout=timeout)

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
    if len(location) != 3 or location[0] != str(root) or location[2] == "HEAD":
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
        if not allow_work_changes:
            raise ValueError("Checkout or branch changed.")
        if not _swe_git_ok(root, "merge-base", "--is-ancestor", commit, head, timeout=timeout):
            raise ValueError("Checkout or branch changed.")
    if any(
        os.path.lexists(git_dir / name)
        for name in (
            "MERGE_HEAD",
            "REBASE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "sequencer",
            "rebase-merge",
            "rebase-apply",
            "index.lock",
        )
    ):
        raise ValueError("Active Git operation.")
    entries = git("ls-files", "-v", "-z")
    for row in entries.split(b"\0"):
        if row and row[:2] != b"H ":
            raise ValueError("Hidden or unresolved index entries are not allowed.")
    status = git(
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=none",
    )
    if not allow_work_changes:
        if status:
            raise ValueError("Checkout is not clean.")
    else:
        for row in filter(None, status.split(b"\0")):
            if len(row) < 4 or row[2:3] != b" ":
                raise ValueError("Checkout has ambiguous worktree state.")
            code = row[:2]
            if code in (b"AA", b"DD") or b"U" in code:
                raise ValueError("Unresolved index.")
            try:
                relative = row[3:].decode("utf-8")
            except UnicodeDecodeError:
                raise ValueError("Checkout has ambiguous worktree path.") from None
            if _swe_instruction_path(relative):
                raise ValueError(f"Instruction drift in target checkout: {relative}")
            path = root / relative
            if code in (b" D", b"D "):
                continue
            if not os.path.lexists(path):
                raise ValueError(f"Worktree entry needs reconciliation: {relative}")
            try:
                file_info = path.lstat()
            except OSError:
                raise ValueError(f"Worktree entry needs reconciliation: {relative}") from None
            if stat.S_ISLNK(file_info.st_mode) or not stat.S_ISREG(file_info.st_mode):
                raise ValueError(f"Worktree entry needs reconciliation: {relative}")
    ignored = git(
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
        "--",
        *_SWE_IGNORED_SPECS,
    )
    if any(_ignored_override(raw.decode()) for raw in ignored.split(b"\0") if raw):
        raise ValueError("Ignored native instruction entries are not allowed.")

    def guarded_tree(rev: str) -> dict[str, tuple[str, str, str]]:
        raw = git("ls-tree", "-r", "-z", "--full-tree", rev)
        result: dict[str, tuple[str, str, str]] = {}
        for item in raw.split(b"\0"):
            if not item:
                continue
            metadata, raw_path = item.split(b"\t", 1)
            mode, kind, oid = metadata.decode().split()
            path = raw_path.decode("utf-8", "surrogateescape")
            if not _swe_instruction_path(path):
                continue
            if mode == "120000":
                if path == ".cursor":
                    target = git("show", f"{rev}:.cursor").decode("utf-8", "replace").strip()
                    if target == ".github":
                        result[path] = (mode, kind, oid)
                        continue
                raw_link = git("cat-file", "blob", oid)
                sibling = _instruction_sibling(path, raw_link)
                target = git("ls-tree", "-z", rev, "--", ":(literal)" + sibling)
                if not target.startswith(b"100644 blob ") or target.count(b"\0") != 1:
                    raise ValueError(f"Unpinned instruction symlink: {path}")
                entry, exact = target[:-1].split(b"\t", 1)
                if exact != sibling.encode():
                    raise ValueError(f"Ambiguous instruction symlink: {path}")
                result[path] = (mode, kind, oid)
                result[sibling] = ("100644", "blob", entry.decode().split()[2])
                if rev == head:
                    link = root / path
                    if not link.is_symlink() or os.readlink(link).encode() != raw_link:
                        raise ValueError(f"Instruction symlink changed: {path}")
                    if link.resolve(strict=True) != root / sibling:
                        raise ValueError(f"Instruction symlink escaped target: {path}")
                continue
            if mode != "100644":
                raise ValueError(f"Unexpected executable instruction: {path}")
            result[path] = (mode, kind, oid)
        return result

    # Validate the pinned target tree even when no history range is checked.
    current_tree = guarded_tree(head)
    if allow_work_changes:
        for row in filter(None, status.split(b"\0")):
            if row[3:].decode() in current_tree:
                raise ValueError("Instruction drift in target checkout.")
    if base != commit and not _swe_git_ok(
        root, "merge-base", "--is-ancestor", base, commit, timeout=timeout
    ):
        raise ValueError("Checkout or branch changed.")
    live_head = head

    def check_history(base, head, integrated_base=None, generated=None):
        if base == head:
            return
        if not _swe_git_ok(root, "merge-base", "--is-ancestor", base, head, timeout=timeout):
            raise ValueError("Checkout or branch changed.")
        base_tree = guarded_tree(base)
        head_tree = current_tree if head == live_head else guarded_tree(head)
        expected = dict(base_tree)
        if integrated_base or generated:
            if integrated_base:
                if not _COMMIT.fullmatch(integrated_base) or not _swe_git_ok(
                    root, "merge-base", "--is-ancestor", integrated_base,
                    head, timeout=timeout
                ):
                    raise ValueError("The tracked integration input is absent.")
                upstream = guarded_tree(integrated_base)
                # A merge may preserve the writer's original file or take
                # exactly the tracked input. No third variant is authorized.
                for path in set(expected) | set(upstream):
                    if head_tree.get(path) == upstream.get(path):
                        if path in upstream:
                            expected[path] = upstream[path]
                        else:
                            expected.pop(path, None)
            # The project renderer attests the complete inventory of each
            # mirrored group. Only matching groups present on both sides
            # can remove retired outputs. Local skills stay protected.
            if generated:
                mirrors = (".agents/skills/", ".github/skills/")
                groups = [{path[len(prefix):].split("/")[0] for path in generated
                           if path.startswith(prefix) and "/" in path[len(prefix):]}
                          for prefix in mirrors]
                for group in groups[0] & groups[1]:
                    prefixes = tuple(prefix + group + "/" for prefix in mirrors)
                    for path in expected.keys() - generated.keys():
                        if path.startswith(prefixes):
                            del expected[path]
            for path, blob in (generated or {}).items():
                if path == "AGENTS.md":
                    # The catalog renderer checks the workflow prefix only.
                    # Preserve the reviewed project section byte for byte.
                    marker = b"<!-- template-part: project -->"
                    # The tracked project text can change concurrently with
                    # the generated workflow prefix. Preserve both changes.
                    prior = (upstream if integrated_base else expected).get(path)
                    if prior is None or prior[0] != "100644":
                        raise _InstructionDrift("Instruction history drift in target checkout: AGENTS.md")
                    before = git("cat-file", "blob", prior[2]).split(marker)
                    after = git("cat-file", "blob", blob).split(marker)
                    if len(before) != 2 or len(after) != 2 or before[1] != after[1]:
                        raise _InstructionDrift("Instruction history drift in target checkout: AGENTS.md")
                if _swe_instruction_path(path):
                    expected[path] = ("100644", "blob", blob)
        if head_tree != expected:
            changed = sorted(
                path
                for path in set(head_tree) | set(expected)
                if head_tree.get(path) != expected.get(path)
            )
            raise _InstructionDrift(
                "Instruction history drift in target checkout: "
                + (changed[0] if changed else "guarded")
            )
        shallow = git("rev-parse", "--is-shallow-repository").strip()
        if shallow == b"true":
            raise ValueError("Target checkout history is incomplete.")
        # Only the named, independently pinned upstream history can be
        # excluded. Inspect all intermediate writer commits as before.
        exclude = ["^" + integrated_base] if integrated_base else []
        revisions = git("rev-list", f"{base}..{head}", *exclude).decode().splitlines()
        if head not in revisions and head != integrated_base:
            raise ValueError("Target checkout history is incomplete.")
        for revision in revisions:
            if revision == head:
                continue
            tree = guarded_tree(revision)
            # Permit the exact tracked instructions once the integration
            # commit is actually in this intermediate revision's ancestry.
            if (integrated_base and tree == upstream
                    and _swe_git_ok(root, "merge-base", "--is-ancestor",
                                    integrated_base, revision, timeout=timeout)):
                continue
            if tree != base_tree:
                changed = sorted(
                    path
                    for path in set(tree) | set(base_tree)
                    if tree.get(path) != base_tree.get(path)
                )
                raise _InstructionDrift(
                    "Instruction history drift in target checkout: "
                    + (changed[0] if changed else "guarded")
                )
    if allow_work_changes and (integrated_base or generated):
        raise ValueError("Require a clean integration checkout.")
    try:
        check_history(base, head, integrated_base, generated)
    except _InstructionDrift:
        # Recheck each completed interval against its own authenticated inputs.
        # No current work or unrecorded intermediate commit inherits an allowance.
        if (not repair or not repair.get("delivery_id") or base == commit
                or repair.get("cwd") != str(root) or repair.get("commit") != commit):
            raise
        from . import successor
        start = base
        for end, upstream, outputs in successor.instruction_history(repair, base):
            check_history(start, end, upstream, outputs)
            start = end
        if start != commit:
            raise
        check_history(commit, head)
    try:
        ref = git("symbolic-ref", "-q", "HEAD").decode().strip()
    except ValueError:
        raise ValueError("Checkout or branch changed.") from None
    if not ref:
        raise ValueError("Checkout or branch changed.")
    return {
        "head": head,
        "branch": location[2],
        "ref": ref,
        "root": str(root),
        "git_dir": str(git_dir),
    }

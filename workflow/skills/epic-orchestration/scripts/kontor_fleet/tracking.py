"""Follow approved project configuration without moving an active checkout."""

from __future__ import annotations

import hashlib
import json
import math
import os
import re
import stat
import subprocess
import tempfile
import time
from pathlib import Path

from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass


class SelectionError(ValueError):
    """The declared source or its installation could not be verified."""


class SelectionPublished(SelectionError):
    """The new selector was published, but flushing its folder failed."""


_SELECTION_UNFLUSHED = (
    "The selector could not be confirmed on disk: its folder could not be flushed. "
    "Run the same command again to retry."
)


_REVISION = re.compile(r"[a-f0-9]{40}(?:[a-f0-9]{24})?")


def _private_makedirs(path: Path) -> None:
    """Create only missing directories privately, leaving existing modes untouched."""
    missing = []
    current = path
    while not os.path.lexists(current):
        missing.append(current)
        parent = current.parent
        if parent == current:
            break
        current = parent
    for directory in reversed(missing):
        try:
            directory.mkdir(mode=0o700)
        except FileExistsError:
            continue
        directory.chmod(0o700)


def _configured_path(text: str) -> Path | None:
    """Parse an absolute local setting path; allow benign slash and dot spellings."""
    if not isinstance(text, str) or not text or "\x00" in text or "\n" in text or "\r" in text:
        return None
    try:
        text.encode("utf-8")
    except UnicodeEncodeError:
        return None
    candidate = Path(text)
    if (
        not candidate.is_absolute()
        or text.startswith("//")
        or ".." in Path(text).parts
        or len(candidate.parts) < 2
    ):
        return None
    return candidate


def _selector_syntax(text: str) -> Path | None:
    """Parse one strict absolute lexical path spelling without resolving it."""
    if not text or "\x00" in text or "\n" in text or "\r" in text:
        return None
    try:
        text.encode("utf-8")
    except UnicodeEncodeError:
        return None
    candidate = Path(text)
    if (
        not candidate.is_absolute()
        or text.startswith("//")
        or str(candidate) != text
        or ".." in candidate.parts
        or "." in candidate.parts
        or len(candidate.parts) < 2
    ):
        return None
    return candidate


def _selector_target(text: str) -> Path | None:
    """Accept only an absolute, lexical, unlinked existing path spelling."""
    candidate = _selector_syntax(text)
    if candidate is None:
        return None
    try:
        if candidate.resolve(strict=True) != candidate or candidate.is_symlink():
            return None
    except (OSError, ValueError, RuntimeError):
        return None
    return candidate


def _same_selector(left: Path, right: Path) -> bool:
    """Compare selector paths by physical identity, across equivalent spellings."""
    try:
        return left == right or left.samefile(right)
    except OSError:
        return False


def _selection_under_text(text: str, root: Path) -> Path | None:
    """Validate a release selector under root; only its final revision folder may be missing."""
    candidate = _selector_syntax(text)
    if candidate is None or not _REVISION.fullmatch(candidate.name):
        return None
    try:
        parent = candidate.parent
        if parent.resolve(strict=True) != parent or candidate.is_symlink():
            return None
    except (OSError, ValueError, RuntimeError):
        return None
    if not _same_selector(parent, root):
        return None
    return root / candidate.name


def _selection_under(path: Path, root: Path) -> Path | None:
    """Normalize a valid selector path under root without changing stored spelling."""
    return _selection_under_text(str(path), root)


def _selector_text(target: Path) -> str | None:
    """Read one private strict selector file and return its single stored path line."""
    try:
        info = target.lstat()
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_nlink != 1
            or info.st_mode & 0o077
            or info.st_size > 4 * 1024 * 1024
        ):
            return None
        raw = target.read_bytes()
    except OSError:
        return None
    try:
        text = raw.decode("utf-8")
    except UnicodeError:
        return None
    if not text.endswith("\n") or "\n" in text[:-1] or "\r" in text:
        return None
    return text[:-1]


def _stored_selection(target: Path) -> Path | None:
    """Return the valid unchanged physical target stored in a selector file."""
    text = _selector_text(target)
    if text is None:
        return None
    return _selector_target(text)


class FetchError(SelectionError):
    """An upstream refresh could not be confirmed."""


@contextmanager
def selection_lock(selector: Path) -> Iterator[None]:
    """Serialize explicit binding and automatic pointer changes."""
    import fcntl

    parent = selector.parent
    _private_makedirs(parent)
    fd = os.open(parent, os.O_DIRECTORY | os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def write_selection(target: Path, path: Path) -> None:
    """Persist one already validated absolute explicit selection durably."""

    _private_makedirs(target.parent)
    existing = _stored_selection(target)
    requested = _selector_target(str(path)) if path.is_absolute() else None
    if existing is None or requested is None or not _same_selector(existing, requested):
        with tempfile.TemporaryDirectory(dir=target.parent) as staging:
            temporary = Path(staging) / target.name
            with open(temporary, "w", encoding="utf-8") as output:
                output.write(f"{path}\n")
                output.flush()
                temporary.chmod(0o600)
                os.fsync(output.fileno())
            os.replace(temporary, target)
    if os.name == "posix":
        try:
            directory = os.open(
                target.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
            )
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        except OSError as exc:
            raise SelectionPublished(_SELECTION_UNFLUSHED) from exc


_MAX_AGE = 300


def _git(repo: Path, *args: str, data: bytes | None = None) -> bytes:
    """Use the enrolled repository even inside another Git operation."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_TERMINAL_PROMPT="0", GIT_NO_LAZY_FETCH="1")
    try:
        return subprocess.run(
            ["git", "--no-replace-objects", "-C", repo, *args],
            input=data,
            capture_output=True,
            env=env,
            check=True,
            timeout=35,
        ).stdout
    except subprocess.SubprocessError as exc:
        error = FetchError if args[0] == "fetch" else SelectionError
        raise error(f"project {args[0]} failed in {repo}") from exc


def _origin(repo: Path) -> str:
    """Pin the effective remote without storing connection strings."""
    url = _git(repo, "remote", "get-url", "origin").strip()
    return hashlib.sha256(url).hexdigest()


def _blobs(repo: Path, tree: str) -> dict[Path, bytes]:
    """Read only regular files, by object ID. Never run checkout filters."""
    entries = _git(repo, "ls-tree", "-rz", tree).split(b"\0")[:-1]
    files: dict[Path, bytes] = {}
    for entry in entries:
        header, name = entry.split(b"\t", 1)
        mode, kind, oid = header.split()
        path = Path(name.decode())
        if (
            mode != b"100644"
            or kind != b"blob"
            or path.is_absolute()
            or ".." in path.parts
            or path in files
            or path.name == "host.yml"
        ):
            raise SelectionError("unsupported entry in master config")
        files[path] = oid
    if not files:
        raise SelectionError("empty master config")
    batch = b"".join(oid + b"\n" for oid in files.values())
    raw = _git(repo, "cat-file", "--batch", data=batch)
    for path, oid in files.items():
        header, raw = raw.split(b"\n", 1)
        found, kind, size = header.split()
        length = int(size)
        if found != oid or kind != b"blob" or raw[length : length + 1] != b"\n":
            raise SelectionError("invalid master config blob")
        files[path], raw = raw[:length], raw[length + 1 :]
    return files


def _save(path: Path, value: dict[str, object]) -> None:
    """Replace a private local record after all validation succeeds."""
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        draft = Path(tmp) / path.name
        draft.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")
        draft.chmod(0o600)
        os.replace(draft, path)


def _profile(root: Path) -> dict[str, str]:
    """Load only a private enrollment created by the machine owner."""
    path = root / "follow.json"
    try:
        info = path.lstat()
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_nlink != 1
            or info.st_mode & 0o077
        ):
            raise SelectionError("unsafe master binding")
        raw = path.read_bytes()
    except SelectionError:
        raise
    except OSError:
        raise SelectionError("invalid master binding") from None
    try:
        value = json.loads(raw)
    except (UnicodeError, ValueError):
        raise SelectionError("invalid master binding") from None
    if (
        not isinstance(value, dict)
        or not {"repo", "origin", "project", "revision", "checked"} <= value.keys()
        or not all(isinstance(v, str) and v for v in value.values())
        or not re.fullmatch(r"[0-9a-f]{64}", value["origin"])
        or not _REVISION.fullmatch(value["revision"])
        or ("realm_id" in value and not {"targets", "state_root", "kontor"} <= value.keys())
    ):
        raise SelectionError("invalid master binding")
    try:
        checked = float(value["checked"])
    except ValueError:
        raise SelectionError("invalid master binding") from None
    if not math.isfinite(checked) or checked < 0:
        raise SelectionError("invalid master binding")
    if "targets" in value:
        try:
            targets = json.loads(value["targets"])
        except (TypeError, ValueError):
            raise SelectionError("invalid master binding") from None
        if not isinstance(targets, list) or any(
            not isinstance(target, str) or _configured_path(target) is None
            for target in targets
        ):
            raise SelectionError("invalid master binding")
    if "consumer" in value and _configured_path(value["consumer"]) is None:
        raise SelectionError("invalid master binding")
    return value


@dataclass(frozen=True)
class Tracker:
    """Track an approved branch. Applications supply their project validation."""

    selector: Path
    project_key: Callable[[Path], str]
    fleet_path: Callable[[Path], Path]
    branch: str
    config_path: str = "config"
    enrollment: Callable[[], dict] | None = None
    before_select: Callable[[Path], None] | None = None

    def bound_profile(self, root: Path) -> dict[str, str]:
        """Recheck project enrollment inside the selector lock and on watched effects."""
        profile = _profile(root)
        if self.enrollment is not None:
            source = self.enrollment()
            if source.get("source") != "tracked" or any(
                source.get(k) != profile.get(k)
                for k in ("repo", "origin", "project", "config_path", "branch")
            ):
                raise SelectionError("Tracked source drifted.")
        return profile

    def saved_selection(self, root: Path) -> Path:
        """Read the private selector strictly; permit only a missing final revision folder."""
        try:
            self.selector.lstat()
        except FileNotFoundError:
            raise SelectionError("Missing tracked selector.") from None
        except OSError:
            raise SelectionError("Invalid tracked selector.") from None
        text = _selector_text(self.selector)
        if text is None:
            raise SelectionError("Invalid tracked selector.")
        candidate = _selection_under_text(text, root)
        if candidate is None:
            raise SelectionError("Invalid tracked selector.")
        return candidate

    def _selector_missing(self) -> bool:
        try:
            self.selector.lstat()
        except FileNotFoundError:
            return True
        except OSError:
            return False
        return False

    def _verify_follow_selection(self, root: Path, profile: dict[str, str]) -> Path:
        """Prove enrollment, origin, branch and revision before rebuilding a selector."""
        repo = Path(profile["repo"])
        try:
            resolved = repo.resolve(strict=True)
        except OSError:
            raise SelectionError("upstream repository moved") from None
        if (
            profile.get("branch") != self.branch
            or profile.get("config_path", "config") != self.config_path
        ):
            raise SelectionError("enrolled release branch changed")
        if not repo.is_absolute() or resolved != repo:
            raise SelectionError("upstream repository moved")
        if _origin(repo) != profile["origin"]:
            raise SelectionError("upstream origin changed")
        tree = self.tree(repo, profile["revision"])
        dest = root / tree
        files = _blobs(repo, tree)
        if os.path.lexists(dest):
            self.verify_snapshot(dest, files, profile["project"])
        return dest

    def _verify_saved_revision(self, saved: Path, profile: dict[str, str]) -> None:
        """Prove a selected tree belongs to the enrolled revision or an earlier release."""
        repo = Path(profile["repo"])
        revision = profile["revision"]
        if saved.name == self.tree(repo, revision):
            return
        commits = _git(
            repo,
            "log",
            "--full-history",
            "--format=%H",
            revision,
            "--",
            self.config_path,
        ).decode().split()
        for commit in commits:
            try:
                if saved.name == self.tree(repo, commit):
                    return
            except SelectionError:
                continue
        raise SelectionError("unproven upstream snapshot")

    def _selector_place(self, root: Path) -> tuple[os.stat_result, os.stat_result, os.stat_result]:
        """Capture physical selector-parent and release-root identity for lock rechecks."""
        try:
            parent = self.selector.parent
            parent_stat = parent.lstat()
            physical_parent = parent.resolve(strict=True)
            return parent_stat, physical_parent.lstat(), root.lstat()
        except (OSError, ValueError, RuntimeError):
            raise SelectionError("unsafe upstream installation") from None

    @property
    def ref(self) -> str:
        """The locally fetched approved branch."""
        return "refs/remotes/origin/" + self.branch

    def _tip(self, repo: Path) -> str:
        """Read the commit Git currently tracks as merged upstream."""
        return _git(repo, "rev-parse", "--verify", self.ref + "^{commit}").decode().strip()

    def tree(self, repo: Path, revision: str) -> str:
        """Resolve the enrolled project subdirectory, never a Git revision expression."""
        name = self.config_path
        if not re.fullmatch(r"[a-f0-9]{40}(?:[a-f0-9]{24})?", revision):
            raise SelectionError("invalid config revision")
        if not name or any(
            not re.fullmatch(r"[A-Za-z0-9_.-]+", part) or part in {".", "..", ".git"}
            for part in name.split("/")
        ):
            raise SelectionError("invalid project configuration path")
        tree = _git(repo, "rev-parse", "--verify", revision + ":" + name).decode().strip()
        if _git(repo, "cat-file", "-t", tree).strip() != b"tree":
            raise SelectionError("project configuration must be a directory")
        return tree

    def _snapshot(self, repo: Path, revision: str, root: Path, project: str) -> Path:
        """Keep validated config trees by content, including all prior versions."""
        tree = self.tree(repo, revision)
        dest = root / tree
        files = _blobs(repo, tree)
        if os.path.lexists(dest):
            self.verify_snapshot(dest, files, project)
            return dest
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            temporary = Path(tmp)
            temporary.chmod(0o700)
            draft = temporary / "config"
            _private_makedirs(draft)
            for name, data in files.items():
                file = draft / name
                _private_makedirs(file.parent)
                file.write_bytes(data)
                file.chmod(0o400)
            if self.project_key(draft) != project:
                raise SelectionError("upstream project mismatch")
            if os.path.lexists(dest):
                raise SelectionError("upstream snapshot appeared during rebuild")
            draft.rename(dest)
        self.verify_snapshot(dest, files, project)
        return dest

    def verify_snapshot(self, dest: Path, files: dict[Path, bytes], project: str) -> None:
        """Verify a retained tree without fetching, creating or selecting anything."""
        try:
            info = dest.lstat()
        except OSError:
            raise SelectionError("invalid snapshot directory") from None
        if (
            dest.is_symlink()
            or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o022
        ):
            raise SelectionError(
                f"invalid snapshot directory preserved at {dest}; "
                "inspect it and move it aside before retrying"
            )
        try:
            entries = list(dest.rglob("*"))
        except OSError:
            raise SelectionError(
                f"unsafe upstream snapshot preserved at {dest}; "
                "inspect it and move it aside before retrying"
            ) from None
        observed = {}
        for entry in entries:
            try:
                entry_info = entry.lstat()
            except OSError:
                raise SelectionError(
                    f"unsafe upstream snapshot preserved at {dest}; "
                    "inspect it and move it aside before retrying"
                ) from None
            if (
                entry.is_symlink()
                or not (
                    stat.S_ISDIR(entry_info.st_mode)
                    or stat.S_ISREG(entry_info.st_mode)
                )
                or entry_info.st_uid != os.getuid()
                or entry_info.st_mode & 0o022
            ):
                raise SelectionError(
                    f"unsafe upstream snapshot preserved at {dest}; "
                    "inspect it and move it aside before retrying"
                )
            if stat.S_ISREG(entry_info.st_mode):
                try:
                    observed[entry.relative_to(dest)] = entry.read_bytes()
                except OSError:
                    raise SelectionError(
                        f"unsafe upstream snapshot preserved at {dest}; "
                        "inspect it and move it aside before retrying"
                    ) from None
        if observed != files:
            raise SelectionError(
                f"modified upstream snapshot preserved at {dest}; "
                "inspect it and move it aside before retrying"
            )

        if self.project_key(dest) != project:
            raise SelectionError("upstream project mismatch")

    def _root(self) -> Path:
        """Keep the follower next to the machine selector."""
        return self.selector.parent.resolve() / "releases"

    def _check_root(self, root: Path) -> None:
        """Refuse unsafe state locations; direct Trackers may use a linked ancestor."""
        try:
            info = root.lstat()
            parent = self.selector.parent
            if self.enrollment is None:
                physical_parent = parent.resolve(strict=True)
                parent_info = physical_parent.lstat()
                parent_ok = (
                    stat.S_ISDIR(parent_info.st_mode)
                    and parent_info.st_uid == os.getuid()
                    and parent_info.st_mode & 0o500 == 0o500
                    and parent_info.st_mode & 0o022 == 0
                    and physical_parent.resolve(strict=True) == physical_parent
                )
            else:
                parent_info = parent.lstat()
                physical_parent = parent
                parent_ok = (
                    stat.S_ISDIR(parent_info.st_mode)
                    and parent_info.st_uid == os.getuid()
                    and parent_info.st_mode & 0o500 == 0o500
                    and parent_info.st_mode & 0o022 == 0
                    and parent.resolve(strict=True) == parent
                )
            selector_link = self.selector.is_symlink()
            root_contained = (
                root.name == "releases"
                and _same_selector(root.parent, physical_parent)
                and root.resolve(strict=True) == root
            )
        except (OSError, ValueError, RuntimeError):
            raise SelectionError("unsafe upstream installation") from None
        if (
            not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o077
            or info.st_mode & 0o500 != 0o500
            or not parent_ok
            or selector_link
            or not root_contained
        ):
            raise SelectionError("unsafe upstream installation")

    def _update(self, root: Path, profile: dict[str, str], *, fetch: bool) -> Path:
        """Publish a whole validated version at one atomic selection boundary."""
        self._check_root(root)
        repo = Path(profile["repo"])
        _git(repo, "check-ref-format", "refs/heads/" + self.branch)
        if (
            profile.get("branch") != self.branch
            or profile.get("config_path", "config") != self.config_path
        ):
            raise SelectionError("enrolled release branch changed")
        if not repo.is_absolute() or repo.resolve(strict=True) != repo:
            raise SelectionError("upstream repository moved")
        if _origin(repo) != profile["origin"]:
            raise SelectionError("upstream origin changed")
        if not fetch and self._tip(repo) != profile.get("revision"):
            fetch = True
        if fetch:
            _git(
                repo,
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "origin",
                "refs/heads/" + self.branch + ":" + self.ref,
            )
        tip = self._tip(repo)
        before = profile.get("revision")
        if before and before != tip:
            _git(repo, "merge-base", "--is-ancestor", before, tip)
        dest = self._snapshot(repo, tip, root, profile["project"])
        if self._tip(repo) != tip or _origin(repo) != profile["origin"]:
            raise SelectionError("upstream moved during selection")
        # Only the final, verified directory may be used for admission.
        # An earlier temporary snapshot can still be discarded or renamed.
        if self.before_select is not None:
            self.before_select(dest)
        if fetch:
            profile["checked"] = str(time.time())
        profile["revision"] = tip
        if fetch:
            _save(root / "follow.json", dict(profile))
        write_selection(self.selector, dest)
        return dest

    def _check_target(self, target: Path, root: Path, repo: Path, project: str) -> None:
        """Only independent installation folders may be updated in place."""
        if (
            target.resolve(strict=True) != target
            or target.is_relative_to(root)
            or target.is_relative_to(repo)
            or self.project_key(target) != project
        ):
            raise SelectionError("invalid replica target")
        for parent in (target, *target.parents):
            if (parent / ".git").exists():
                if _git(target, "ls-files", "--", "orchestration"):
                    raise SelectionError("tracked checkout cannot be a fleet replica")
                break

    def consumer_fleet_dir(self, config_dir: Path) -> Path:
        """A registered installation consumes fleet files from the same snapshot."""
        root = self._root()
        if os.path.lexists(root):
            self._check_root(root)
        if not os.path.lexists(root / "follow.json"):
            return config_dir
        profile = self.bound_profile(root)
        consumer = _configured_path(profile.get("consumer", ""))
        if consumer is None or not _same_selector(consumer, config_dir):
            return config_dir
        try:
            saved = self.saved_selection(root)
        except SelectionError as exc:
            raise SelectionError("enrolled consumer lost upstream selection") from exc
        selected = self.refresh(saved)
        if self.project_key(selected) != self.project_key(config_dir):
            raise SelectionError("consumer project mismatch")
        return selected

    def follow(self, repo: Path, selected: Path, **replicas: str) -> Path:
        """Enroll one owner-selected project. No worktree is switched or pulled."""
        repo = repo.resolve(strict=True)
        try:
            names = json.loads(replicas.get("targets", "[]"))
        except (TypeError, ValueError):
            raise SelectionError("invalid replica target") from None
        if not isinstance(names, list) or any(
            not isinstance(name, str) or _configured_path(name) is None
            for name in names
        ):
            raise SelectionError("invalid replica target")
        if "consumer" in replicas and _configured_path(replicas["consumer"]) is None:
            raise SelectionError("invalid consumer path")
        root = self._root()
        _private_makedirs(root)
        self._check_root(root)
        with selection_lock(self.selector):
            project = self.project_key(selected)
            for name in names:
                self._check_target(_configured_path(name), root, repo, project)
            if "consumer" in replicas and (
                self.project_key(_configured_path(replicas["consumer"])) != project
            ):
                raise SelectionError("consumer project mismatch")
            return self._update(
                root,
                dict(
                    repo=str(repo),
                    origin=_origin(repo),
                    project=project,
                    branch=self.branch,
                    config_path=self.config_path,
                    **replicas,
                ),
                fetch=True,
            )

    def refresh(self, selected: Path | None = None, *, force: bool = False) -> Path:
        """Only automatic selections follow upstream. A local selection stays local."""
        root = self._root()
        if selected is not None:
            if selected.parent != root:
                normalized = _selection_under(selected, root)
                if normalized is None:
                    try:
                        matches_root = (
                            selected.parent.resolve(strict=True) == selected.parent
                            and _same_selector(selected.parent, root)
                        )
                    except (OSError, ValueError, RuntimeError):
                        matches_root = False
                    if matches_root:
                        raise SelectionError("invalid upstream snapshot name")
                    return selected
                selected = normalized
            if not _REVISION.fullmatch(selected.name):
                raise SelectionError("invalid upstream snapshot name")
        elif not force:
            raise SelectionError("Missing tracked selector.")
        self._check_root(root)
        place = self._selector_place(root)
        with selection_lock(self.selector):
            self._check_root(root)
            try:
                current_place = self._selector_place(root)
                unchanged_place = all(
                    os.path.samestat(before, after)
                    for before, after in zip(place, current_place)
                )
                current_root = self._root()
            except (OSError, ValueError, RuntimeError):
                unchanged_place = False
                current_root = None
            if not unchanged_place or current_root != root:
                raise SelectionError("unsafe upstream installation")
            missing_selector = False
            try:
                saved = self.saved_selection(root)
            except SelectionError:
                if not force or not self._selector_missing():
                    raise SelectionError("machine selection changed") from None
                saved = None
                missing_selector = True
            profile = self.bound_profile(root)
            if missing_selector:
                saved = self._verify_follow_selection(root, profile)
            else:
                self._verify_saved_revision(saved, profile)
            age = time.time() - float(profile["checked"])
            fetch = force or not 0 <= age < _MAX_AGE
            try:
                return self._update(root, profile, fetch=fetch)
            except FetchError:
                if force:
                    raise
                # A read during a network outage may retain the last verified pin.
                # New assignments and explicit sync require fresh upstream evidence.
                previous = self._snapshot(
                    Path(profile["repo"]), profile["revision"], root, profile["project"]
                )
                if previous != saved:
                    raise
                _save(
                    root / "refresh-held.json",
                    {"revision": profile["revision"], "observed": time.time()},
                )
                return previous

    def selection_report(self, selected: Path, automatic: bool) -> dict[str, object]:
        """Expose the effective selection without copying any host secrets."""

        fleet = self.fleet_path(selected)
        result: dict[str, object] = {
            "config_dir": str(selected),
            "policy_hash": hashlib.sha256(fleet.read_bytes()).hexdigest(),
            "source": "saved" if automatic else "override",
        }
        root = self._root()
        selected_under = _selection_under(selected, root)
        if automatic and selected_under is not None:
            profile = self.bound_profile(root)
            try:
                saved = self.saved_selection(root)
            except SelectionError:
                saved = None
            if saved is None or not _same_selector(saved, selected_under):
                raise SelectionError("selection advanced during handoff")
            result.update(
                source="origin/" + self.branch,
                revision=profile["revision"],
                checked=float(profile["checked"]),
            )
        return result

    def published_source(
        self,
        selected: Path,
        *,
        verify_project: Callable[[Path, str], None] | None = None,
    ) -> tuple[Path, str]:
        """Verify the already selected release under selection_lock, without a fetch."""
        root = self._root()
        self._check_root(root)
        profile = self.bound_profile(root)
        repo, revision = Path(profile["repo"]), profile["revision"]
        selector = self.selector.lstat()
        selected_under = _selection_under(selected, root)
        try:
            saved = self.saved_selection(root)
        except SelectionError:
            saved = None
        # A read may keep an old snapshot after a fetch failure. A fresh
        # operation must meet the normal automatic selection age limit.
        if (
            not 0 <= time.time() - float(profile["checked"]) < _MAX_AGE
            or not stat.S_ISREG(selector.st_mode)
            or selector.st_uid != os.getuid()
            or selector.st_mode & 0o077
            or selected_under is None
            or saved is None
            or not _same_selector(saved, selected_under)
            or profile.get("branch") != self.branch
            or profile.get("config_path", "config") != self.config_path
            or not repo.is_absolute()
            or repo.resolve(strict=True) != repo
            or _origin(repo) != profile["origin"]
            or self._tip(repo) != revision
            or selected_under.name != self.tree(repo, revision)
        ):
            raise SelectionError("Expected the current published project snapshot.")
        selected = selected_under
        self.verify_snapshot(selected, _blobs(repo, selected.name), profile["project"])
        if verify_project is not None:
            verify_project(repo, revision)
        # Snapshot verification reads every policy file. Recheck the live
        # selection after that work, evaluating its freshness last.
        self._check_root(root)
        latest = self.selector.lstat()
        try:
            latest_saved = self.saved_selection(root)
        except SelectionError:
            latest_saved = None
        if (
            self.bound_profile(root) != profile
            or _origin(repo) != profile["origin"]
            or self._tip(repo) != revision
            or not os.path.samestat(latest, selector)
            or latest.st_mode != selector.st_mode
            or latest.st_uid != selector.st_uid
            or latest_saved is None
            or not _same_selector(latest_saved, selected)
            or not 0 <= time.time() - float(profile["checked"]) < _MAX_AGE
        ):
            raise SelectionError("Published selection changed during verification.")
        return repo, revision

    def sync_replicas(self, selected: Path) -> dict[str, object]:
        """Propagate only the five enrolled fleet files at the release boundary."""
        import yaml
        from .release import reconcile

        root = self._root()
        self._check_root(root)
        with selection_lock(self.selector):
            selected_under = _selection_under(selected, root)
            try:
                saved = self.saved_selection(root)
            except SelectionError:
                saved = None
            if (
                selected_under is None
                or saved is None
                or not _same_selector(saved, selected_under)
            ):
                raise SelectionError("upstream selection changed before release")
            selected = selected_under
            profile = self.bound_profile(root)
            targets = []
            for text in json.loads(profile.get("targets", "[]")):
                path = _configured_path(text)
                if path is None:
                    raise SelectionError("invalid master binding")
                targets.append(path)
            if not targets:
                return {"status": "not_enrolled"}
            repo = Path(profile["repo"])
            if (
                profile.get("branch") != self.branch
                or profile.get("config_path", "config") != self.config_path
                or _origin(repo) != profile["origin"]
                or self._tip(repo) != profile["revision"]
                or selected.name != self.tree(repo, profile["revision"])
            ):
                raise SelectionError("upstream changed before release")
            self.verify_snapshot(selected, _blobs(repo, selected.name), profile["project"])
            for target in targets:
                self._check_target(target, root, repo, profile["project"])
            digest = str(self.selection_report(selected, True)["policy_hash"])
            try:
                result = reconcile(
                    repo,
                    targets,
                    True,
                    merged_source=True,
                    expected_revision=profile["revision"],
                    expected_project=profile["project"],
                    branch=self.branch,
                    config_path=self.config_path,
                )
                if "realm_id" in profile:
                    from .replica import replicate

                    result["realm"] = replicate(
                        targets[0],
                        Path(profile["state_root"]),
                        profile["realm_id"],
                        digest,
                        authorized=True,
                        kontor=Path(profile["kontor"]),
                        receipt_dir=root / "receipts",
                    )
            except (
                OSError,
                ValueError,
                subprocess.SubprocessError,
                yaml.YAMLError,
            ) as exc:
                result = {"status": "held", "reason": str(exc)}
            _save(root / "last-release.json", dict(result))
            return result

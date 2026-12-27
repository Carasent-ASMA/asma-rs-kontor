"""Follow approved project configuration without moving an active checkout."""

from __future__ import annotations

import hashlib
import json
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


class FetchError(SelectionError):
    """An upstream refresh could not be confirmed."""


@contextmanager
def selection_lock(selector: Path) -> Iterator[None]:
    """Serialize explicit binding and automatic pointer changes."""
    import fcntl

    parent = selector.parent
    parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(parent, os.O_DIRECTORY | os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def write_selection(target: Path, path: Path) -> None:
    """Persist one already validated absolute explicit selection."""

    target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.TemporaryDirectory(dir=target.parent) as staging:
        temporary = Path(staging) / target.name
        temporary.write_text(f"{path}\n", encoding="utf-8")
        temporary.chmod(0o600)
        os.replace(temporary, target)


_MAX_AGE = 300
_PIN = re.compile(r"([a-f0-9]{40}(?:[a-f0-9]{24})?)(?:\.([a-f0-9]{64}))?")
_FLEET = Path("orchestration/fleet.yml")


def _priority_file(profile: dict[str, str], root: Path) -> bytes | None:
    """One explicitly enrolled, operator-owned source, never a derived replica."""
    if "shared_fleet" not in profile:
        return None
    path = Path(profile["shared_fleet"])
    targets = [root, Path(profile["repo"]), *map(Path, json.loads(profile.get("targets", "[]")))]
    if "consumer" in profile:
        targets.append(Path(profile["consumer"]))
    info = path.lstat()
    if (
        not path.is_absolute() or path.resolve(strict=True) != path
        or path.suffix not in {".yml", ".yaml"} or not stat.S_ISREG(info.st_mode)
        or info.st_uid != os.getuid() or info.st_mode & 0o077 or info.st_size > 4 * 1024 * 1024
        or info.st_nlink != 1 or any(path.is_relative_to(target) for target in targets)
        or path.parent.stat().st_mode & 0o022
    ):
        raise SelectionError("Expected a private fleet file outside the source and replicas.")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        if not os.path.samestat(info, os.fstat(stream.fileno())):
            raise SelectionError("Fleet file changed.")
        data = stream.read(4 * 1024 * 1024 + 1)
        if len(data) != info.st_size:
            raise SelectionError("Private fleet changed during read.")
        return data


def _declared_fleet(files: dict[Path, bytes]) -> Path:
    """Select the priority input from the same verified tree as its policy."""
    from . import direct

    try:
        source = files[Path("orchestration/orchestration.yml")]
        entry = direct._mapping(direct.load_settings(source))
        project = direct._mapping(entry.get("project"))
        name = entry.get("fleet")
        if entry.get("schema_version") != 1 or project.get("fleet", name) != name:
            raise SelectionError("Inconsistent project configuration.")
        path = direct._relative_yaml(name)
        if path not in files:
            raise SelectionError("Missing declared fleet.")
        return path
    except (KeyError, direct.DirectRouteError, direct.yaml.YAMLError) as exc:
        raise SelectionError("Invalid fleet reference.") from exc


def _priorities(files: dict[Path, bytes], personal: bytes, fleet: Path = _FLEET) -> str:
    """Allow reordering approved steps. Never change bindings or eligibility."""
    import yaml
    from . import direct

    def parse(data):
        doc = direct.load_settings(
            data if isinstance(data, bytes) else data.encode("utf-8")
        )
        if not isinstance(doc, dict) or doc.get("schema_version") != 2:
            raise SelectionError("Expected a version 2 fleet.")
        chains = doc.get("chains")
        if not isinstance(chains, dict) or not chains:
            raise SelectionError("Expected a nonempty fleet.")
        if not all(
            isinstance(name, str) and isinstance(chain, list)
            and all(isinstance(step, list) and all(isinstance(rung, str) for rung in step)
                    for step in chain)
            for name, chain in chains.items()
        ):
            raise SelectionError("Invalid fleet steps.")
        constraints = dict(doc, chains={key: sorted(value) for key, value in chains.items()})
        return doc, json.dumps(constraints, sort_keys=True, allow_nan=False)

    try:
        source_bytes = files[fleet]
        source = source_bytes.decode("utf-8")
        approved, fixed = parse(source_bytes)
        requested, proposed = parse(personal)
        if fixed != proposed:
            raise SelectionError("Shared priorities cannot change published fleet constraints.")
        # Never install private YAML, even when this parser regards a scalar,
        # alias or tag as equivalent. Copy only a permutation of approved
        # steps. Keep every other byte from the verified upstream document.
        if approved["chains"] != requested["chains"]:
            chains = {
                key: [steps[steps.index(step)] for step in requested["chains"][key]]
                for key, steps in approved["chains"].items()
            }
            root = yaml.compose(source, Loader=yaml.SafeLoader)
            node, = (v for k, v in root.value if k.value == "chains")
            text = json.dumps(chains, ensure_ascii=False, separators=(",", ":"))
            if not node.flow_style:
                text += "\n"
            rendered = (source[:node.start_mark.index] + text + source[node.end_mark.index:]).encode()
            check, actual = parse(rendered)
            new_bytes = rendered
            if actual != fixed or check["chains"] != chains:
                raise SelectionError("Cannot preserve published controls.")
            files[fleet] = new_bytes
    except (
        KeyError, TypeError, UnicodeDecodeError, yaml.YAMLError, RecursionError,
        direct.DirectRouteError,
    ) as exc:
        raise SelectionError("Invalid fleet input.") from exc
    return hashlib.sha256(files[fleet]).hexdigest()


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
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise SelectionError("unsafe master binding")
    value = json.loads(path.read_bytes())
    if (
        not isinstance(value, dict)
        or not {"repo", "origin", "project", "revision", "checked"} <= value.keys()
        or not all(isinstance(v, str) for v in value.values())
        or not re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", value["revision"])
        or ("realm_id" in value and not {"targets", "state_root", "kontor"} <= value.keys())
    ):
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

    def verify_pin(self, pin: Path, profile: dict[str, str], *, retained: bool = False) -> None:
        """Verify the Git base and a separately pinned optional fleet without refreshing."""
        match = _PIN.fullmatch(pin.name)
        if pin.parent != self._root() or not match or pin.is_symlink():
            raise SelectionError("Invalid release snapshot.")
        repo = Path(profile["repo"])
        tree, digest = match.groups()
        if not retained and self.tree(repo, profile["revision"]) != tree:
            raise SelectionError("Published selection changed.")
        files = _blobs(repo, tree)
        if retained:
            from .project import _regular
            personal = _regular(pin / _declared_fleet(files)) if digest else None
        else:
            personal = _priority_file(profile, pin.parent)
        expected = _priorities(files, personal, _declared_fleet(files)) if personal is not None else None
        if digest != expected:
            raise SelectionError("Selected fleet changed. Synchronize the selection.")
        self.verify_snapshot(pin, files, profile["project"])

    def _snapshot(
        self, repo: Path, revision: str, root: Path, project: str, personal: bytes | None = None
    ) -> Path:
        """Keep validated config trees by content, including all prior versions."""
        tree = self.tree(repo, revision)
        files = _blobs(repo, tree)
        if personal is not None:
            tree += "." + _priorities(files, personal, _declared_fleet(files))
        dest = root / tree
        if not dest.exists():
            with tempfile.TemporaryDirectory(dir=root) as tmp:
                draft = Path(tmp) / "config"
                for name, data in files.items():
                    file = draft / name
                    file.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                    file.write_bytes(data)
                    file.chmod(0o400)
                if self.project_key(draft) != project:
                    raise SelectionError("upstream project mismatch")
                draft.rename(dest)
        self.verify_snapshot(dest, files, project)
        return dest

    def verify_snapshot(self, dest: Path, files: dict[Path, bytes], project: str) -> None:
        """Verify a retained tree without fetching, creating or selecting anything."""
        if dest.is_symlink() or not dest.is_dir():
            raise SelectionError("invalid snapshot directory")
        entries = list(dest.rglob("*"))
        if any(f.is_symlink() or not (f.is_dir() or f.is_file()) for f in entries):
            raise SelectionError("unsafe upstream snapshot")
        observed = {f.relative_to(dest): f.read_bytes() for f in entries if f.is_file()}
        if observed != files:
            raise SelectionError(f"modified upstream snapshot preserved at {dest}")

        if self.project_key(dest) != project:
            raise SelectionError("upstream project mismatch")

    def _root(self) -> Path:
        """Keep the follower next to the machine selector."""
        return self.selector.parent.resolve() / "releases"

    def _check_root(self, root: Path) -> None:
        """Refuse unsafe state locations, including linked directories."""
        info = root.lstat()
        if (
            not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o077
            or self.selector.is_symlink()
        ):
            raise SelectionError("unsafe upstream installation")

    def _update(self, root: Path, profile: dict[str, str], *, fetch: bool,
                restore: bool = False) -> Path:
        """Publish a whole validated version at one atomic selection boundary."""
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
            if restore:
                raise SelectionError("Tracked tip changed. Reconcile upstream before rollback.")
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
        personal = _priority_file(profile, root)
        dest = self._snapshot(repo, tip, root, profile["project"], personal)
        if personal != _priority_file(profile, root):
            raise SelectionError("Priorities changed during selection.")
        if self._tip(repo) != tip or _origin(repo) != profile["origin"]:
            raise SelectionError("upstream moved during selection")
        # Only the final, verified directory may be used for admission.
        # An earlier temporary snapshot can still be discarded or renamed.
        if self.before_select is not None:
            self.before_select(dest)
        if fetch:
            profile["checked"] = str(time.time())
        profile["revision"] = tip
        if fetch or restore:
            _save(root / "follow.json", dict(profile))
        selection = self.selector
        if not selection.exists() or selection.read_text().strip() != str(dest):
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
        if not (root / "follow.json").is_file():
            return config_dir
        self._check_root(root)
        profile = self.bound_profile(root)
        if profile.get("consumer") != str(config_dir.resolve()):
            return config_dir
        saved = Path(self.selector.read_text().strip())
        if saved.parent != root:
            raise SelectionError("enrolled consumer lost upstream selection")
        selected = self.refresh(saved)
        if self.project_key(selected) != self.project_key(config_dir):
            raise SelectionError("consumer project mismatch")
        return selected

    def follow(self, repo: Path, selected: Path, **replicas: str) -> Path:
        """Enroll one owner-selected project. No worktree is switched or pulled."""
        repo = repo.resolve(strict=True)
        root = self._root()
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        self._check_root(root)
        with selection_lock(self.selector):
            if os.path.lexists(root / "follow.json"):
                previous = self.bound_profile(root)
                if {"shared_fleet", "installed_priorities", "pending_priorities"}.intersection(previous):
                    raise SelectionError("Restore published priorities before replacing enrollment.")
            project = self.project_key(selected)
            for name in json.loads(replicas.get("targets", "[]")):
                self._check_target(Path(name), root, repo, project)
            if "consumer" in replicas and self.project_key(Path(replicas["consumer"])) != project:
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

    def set_priorities(self, selected: Path, path: Path | None) -> Path:
        """Update only the enrolled machine's optional priorities. None restores defaults."""
        root = self._root()
        self._check_root(root)
        with selection_lock(self.selector):
            if (
                self.enrollment is not None or selected.parent != root
                or Path(self.selector.read_text().strip()) != selected
                or not _PIN.fullmatch(selected.name)
            ):
                raise SelectionError("Expected the enrolled machine selection.")
            profile = self.bound_profile(root)
            if path is not None:
                profile["shared_fleet"] = str(path)
            else:
                profile.pop("shared_fleet", None)
            # Offline restoration uses the already checked release. Do not
            # renew freshness or move to a different upstream revision.
            return self._update(root, profile, fetch=path is not None, restore=path is None)

    def refresh(self, selected: Path, *, force: bool = False) -> Path:
        """Only automatic selections follow upstream. A local selection stays local."""
        root = self._root()
        if selected.parent != root:
            return selected
        if not _PIN.fullmatch(selected.name):
            raise SelectionError("invalid upstream snapshot name")
        self._check_root(root)
        with selection_lock(self.selector):
            saved = Path(self.selector.read_text().strip())
            if saved.parent != root or not _PIN.fullmatch(saved.name):
                raise SelectionError("machine selection changed")
            profile = self.bound_profile(root)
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
                    Path(profile["repo"]), profile["revision"], root, profile["project"],
                    _priority_file(profile, root),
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
        if automatic and selected.parent == self._root():
            profile = self.bound_profile(self._root())
            if Path(self.selector.read_text().strip()) != selected:
                raise SelectionError("selection advanced during handoff")
            if "shared_fleet" in profile:
                result["shared_fleet"] = profile["shared_fleet"]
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
        # A read may keep an old snapshot after a fetch failure. A fresh
        # operation must meet the normal automatic selection age limit.
        if (
            not 0 <= time.time() - float(profile["checked"]) < _MAX_AGE
            or not stat.S_ISREG(selector.st_mode)
            or selector.st_uid != os.getuid()
            or selector.st_mode & 0o077
            or selected.parent != root
            or self.selector.read_text().strip() != str(selected)
            or profile.get("branch") != self.branch
            or profile.get("config_path", "config") != self.config_path
            or not repo.is_absolute()
            or repo.resolve(strict=True) != repo
            or _origin(repo) != profile["origin"]
            or self._tip(repo) != revision
        ):
            raise SelectionError("Expected the current published project snapshot.")
        source = _priority_file(profile, root)
        self.verify_pin(selected, profile)
        if verify_project is not None:
            verify_project(repo, revision)
        # Snapshot verification reads every policy file. Recheck the live
        # selection after that work, evaluating its freshness last.
        self._check_root(root)
        latest = self.selector.lstat()
        if (
            self.bound_profile(root) != profile
            or _origin(repo) != profile["origin"]
            or self._tip(repo) != revision
            or _priority_file(profile, root) != source
            or not os.path.samestat(latest, selector)
            or latest.st_mode != selector.st_mode
            or latest.st_uid != selector.st_uid
            or self.selector.read_text().strip() != str(selected)
            or not 0 <= time.time() - float(profile["checked"]) < _MAX_AGE
        ):
            raise SelectionError("Published selection changed during verification.")
        return repo, revision

    def sync_replicas(self, selected: Path) -> dict[str, object]:
        """Propagate only the five enrolled fleet files at the release boundary."""
        import yaml
        from .release import read, reconcile

        root = self._root()
        self._check_root(root)
        with selection_lock(self.selector):
            if selected.parent != root or Path(self.selector.read_text().strip()) != selected:
                raise SelectionError("upstream selection changed before release")
            profile = self.bound_profile(root)
            targets = [Path(p) for p in json.loads(profile.get("targets", "[]"))]
            if not targets:
                return {"status": "not_enrolled"}
            repo = Path(profile["repo"])
            if (
                profile.get("branch") != self.branch
                or profile.get("config_path", "config") != self.config_path
                or _origin(repo) != profile["origin"]
                or self._tip(repo) != profile["revision"]
            ):
                raise SelectionError("upstream changed before release")
            self.verify_pin(selected, profile)
            for target in targets:
                self._check_target(target, root, repo, profile["project"])
            digest = str(self.selection_report(selected, True)["policy_hash"])
            try:
                options = {}
                pending = set(profile.get("pending_priorities", "").split())
                if "installed_priorities" in profile:
                    pending.add(profile["installed_priorities"])
                if "shared_fleet" in profile:
                    # verify_pin checked these bytes against the enrolled file.
                    if self.fleet_path(selected) != selected / _FLEET:
                        raise SelectionError("Five-file replication requires orchestration/fleet.yml.")
                    priorities = (selected / _FLEET).read_bytes()
                    if hashlib.sha256(priorities).hexdigest() != digest:
                        raise SelectionError("Priorities changed before replication.")
                    options["priorities"] = priorities
                if pending:
                    options["previous_priorities"] = tuple(pending)
                if ("shared_fleet" in profile
                        and profile.get("installed_priorities") != digest):
                    # Publish the accepted digest before the first replica write.
                    # On a crash retain only past digests still present at a target.
                    actual = {
                        hashlib.sha256(data).hexdigest()
                        for target in targets
                        if (data := read(target / _FLEET.parent, _FLEET.name)) is not None
                    } if "pending_priorities" in profile else set()
                    profile["pending_priorities"] = " ".join(sorted((pending & actual) | {digest}))
                    _save(root / "follow.json", dict(profile))
                result = reconcile(
                    repo,
                    targets,
                    True,
                    merged_source=True,
                    expected_revision=profile["revision"],
                    expected_project=profile["project"],
                    branch=self.branch,
                    config_path=self.config_path,
                    **options,
                )
                if options:
                    profile.pop("pending_priorities", None)
                    if "shared_fleet" in profile:
                        profile["installed_priorities"] = digest
                    else:
                        profile.pop("installed_priorities", None)
                    _save(root / "follow.json", dict(profile))
                    self.verify_pin(selected, profile)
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

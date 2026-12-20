"""Select one project's configuration independently of all other checkouts.

A source is a complete project folder. Only the fleet document can be shared,
and only by explicit enrollment. Local input is pinned before first use. No
runtime authority, account state or machine credentials are copied from peers.
"""

from __future__ import annotations

import hashlib
import os
import re
import stat
import tempfile
from collections.abc import Callable
from pathlib import Path

from . import direct, guidance, tracking
from .tracking import SelectionError

ENTRY = Path("orchestration/orchestration.yml")


def _folder(path: Path) -> Path:
    if not path.is_absolute() or path.resolve(strict=True) != path or not path.is_dir():
        raise SelectionError("Expected an existing absolute directory without links.")
    return path


def _regular(path: Path) -> bytes:
    if path.resolve(strict=True) != path or path.stat().st_size > 4 * 1024 * 1024:
        raise SelectionError("Invalid configuration input.")
    if not stat.S_ISREG(path.lstat().st_mode):
        raise SelectionError("Expected a regular configuration file.")
    return path.read_bytes()


def _yaml(data: bytes) -> dict:
    try:
        return direct._mapping(direct.yaml.load(data, Loader=direct._UniqueKeyLoader))
    except direct.yaml.YAMLError:
        raise SelectionError("Invalid YAML configuration.") from None


def _fleet(root: Path) -> Path:
    entry = _yaml(_regular(root / ENTRY))
    project = direct._mapping(entry.get("project"))
    if entry.get("schema_version") != 1 or entry.get("fleet") != project.get("fleet"):
        raise SelectionError("Inconsistent project configuration.")
    return direct._reference(root, entry["fleet"])


def _identity(root: Path) -> str:
    policy = _yaml(_regular(_fleet(root)))
    if policy.get("schema_version") != 2 or not all(
        isinstance(policy.get(k), dict) and policy[k]
        for k in ("domains", "models", "chains", "bindings")
    ):
        raise SelectionError("Invalid fleet policy.")
    return guidance._config(root, include_settings=True)[0]


def _read_local(root: Path, shared: Path | None) -> dict[Path, bytes]:
    """Only configuration documents belong in history. Host mapping stays local."""
    _folder(root)
    data = {}
    fleet = _fleet(root).relative_to(root)
    for entry in root.rglob("*"):
        name = entry.relative_to(root)
        if entry.is_symlink():
            raise SelectionError("Linked configuration entry.")
        if entry.is_dir() or entry.suffix not in {".yaml", ".yml"} or name == Path("host.yml"):
            continue
        data[name] = _regular(shared if shared is not None and name == fleet else entry)
    return data


def _digest(files: dict[Path, bytes]) -> str:
    return guidance._hash({str(k): hashlib.sha256(v).hexdigest() for k, v in files.items()})


def _private(path: Path) -> None:
    _folder(path)
    info = path.lstat()
    if info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise SelectionError("Expected private project state.")


class Project:
    """One private selector per established identity. Never infer from cwd."""

    def __init__(self, config_dir: Path, *, create_state: bool = True):
        self.config = _folder(config_dir)
        self.identity = _identity(self.config)
        root = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
        if not root.is_absolute():
            raise SelectionError("Invalid state root.")
        # A machine may mount its existing XDG state via a home-directory alias.
        # Resolve that root once. Never create the mount or follow a project link.
        if create_state and not root.exists() and not os.environ.get("XDG_STATE_HOME"):
            home = Path.home().resolve(strict=True)
            if root.resolve().is_relative_to(home):
                root.mkdir(mode=0o700, parents=True, exist_ok=True)
        root = root.resolve(strict=True)
        self.state = root / "kontor/projects" / self.identity
        if self.state.resolve() != self.state:
            raise SelectionError("Linked project state.")
        if self.state.is_relative_to(self.config) or self.config.is_relative_to(self.state):
            raise SelectionError("Keep project state outside the configuration.")
        self.record = self.state / "source.json"
        self.selector = self.state / "selected"
        self.history = self.state / "history"

    def _profile(self) -> dict:
        _private(self.state)
        value, _ = guidance._json(self.record)
        if value.get("config_dir") != str(self.config) or value.get("project") != self.identity:
            raise SelectionError("This identity belongs to another configuration directory.")
        return value

    def tracker(self, *, validate: Callable[[Path], object] | None = None) -> tracking.Tracker:
        conf = self._profile()
        if conf["source"] != "tracked":
            raise SelectionError("A tracked project is required for delegated supervision.")

        def identity(pin):
            key = _identity(pin)
            if validate is not None:
                validate(pin)
            return key

        return tracking.Tracker(
            self.selector,
            identity,
            _fleet,
            conf["branch"],
            conf["config_path"],
            self._profile,
        )

    def bind(
        self,
        *,
        repo: Path | None = None,
        branch: str = "master",
        shared: Path | None = None,
    ) -> Path:
        """Enroll once. Changing ownership requires a separate migration."""
        if shared is not None:
            if (
                repo is not None
                or not shared.is_absolute()
                or shared.suffix not in {".yaml", ".yml"}
            ):
                raise SelectionError("A shared fleet needs an explicit local YAML source.")
            _regular(shared)
        self.state.mkdir(mode=0o700, parents=True, exist_ok=True)
        _private(self.state)
        source = dict(
            config_dir=str(self.config),
            project=self.identity,
            source="tracked" if repo else "local",
        )
        if repo:
            _folder(repo)
            if Path(tracking._git(repo, "rev-parse", "--show-toplevel").decode().strip()) != repo:
                raise SelectionError("Expected the repository root.")
            name = self.config.relative_to(repo).as_posix()
            source.update(
                repo=str(repo),
                branch=branch,
                config_path=name,
                origin=tracking._origin(repo),
            )
        if shared:
            source["shared_fleet"] = str(shared)
        # Serialize enrollment separately from the selector lock taken by follow.
        lock = self.state / "enrollment"
        lock.mkdir(mode=0o700, exist_ok=True)
        _private(lock)
        with tracking.selection_lock(lock / "lock"):
            created = not os.path.lexists(self.record)
            if not created:
                if self._profile() != source:
                    raise SelectionError("An existing project binding cannot be silently replaced.")
            else:
                if os.path.lexists(self.selector) or os.path.lexists(
                    self.state / "releases/follow.json"
                ):
                    raise SelectionError("Unidentified selector state.")
                tracking._save(self.record, source)
            try:
                if repo:
                    tracker = self.tracker()
                    if not tracker.selector.exists():
                        return tracker.follow(repo, self.config)
                return self.current(force=True)
            except (OSError, ValueError):
                if (
                    created
                    and not os.path.lexists(self.selector)
                    and not os.path.lexists(self.state / "releases/follow.json")
                    and self._profile() == source
                ):
                    self.record.unlink()
                raise

    def current(
        self, *, force: bool = False, validate: Callable[[Path], object] | None = None
    ) -> Path:
        """Check the consuming operation's policy before publishing a new selection."""
        source = self._profile()
        if source["source"] == "tracked":
            tracker = self.tracker(validate=validate)
            if self.selector.is_symlink() or not self.selector.is_file():
                raise SelectionError("Missing tracked selector.")
            saved = Path(self.selector.read_text().strip())
            if saved.parent != tracker._root():
                raise SelectionError("Invalid tracked selector.")
            return tracker.refresh(saved, force=force)
        if source["source"] != "local":
            raise SelectionError("Unknown configuration source.")
        shared = Path(source["shared_fleet"]) if "shared_fleet" in source else None
        with tracking.selection_lock(self.selector):
            files = _read_local(self.config, shared)
            digest = _digest(files)
            self.history.mkdir(mode=0o700, exist_ok=True)
            _private(self.history)
            pin = self.history / digest
            if not os.path.lexists(pin):
                with tempfile.TemporaryDirectory(dir=self.history) as tmp:
                    stage = Path(tmp) / "config"
                    for rel, raw in files.items():
                        dest = stage / rel
                        dest.parent.mkdir(parents=True, exist_ok=True)
                        dest.write_bytes(raw)
                        dest.chmod(0o400)
                    if _identity(stage) != self.identity:
                        raise SelectionError("Changed project identity.")
                    stage.rename(pin)
            if self.retained(digest) != pin:
                raise SelectionError("Selection changed during snapshot.")
            if validate is not None:
                validate(pin)
            if files != _read_local(self.config, shared):
                raise SelectionError("Selection changed during snapshot.")
            if self.selector.is_symlink():
                raise SelectionError("Linked selection.")
            if not self.selector.exists() or self.selector.read_text().strip() != str(pin):
                tracking.write_selection(self.selector, pin)
            return pin

    def selected(self) -> Path:
        """Read the recorded selector without refreshing the source or writing a pin."""
        _private(self.state)
        info = self.selector.lstat()
        if info.st_uid != os.getuid() or info.st_nlink != 1 or info.st_mode & 0o077:
            raise SelectionError("Unsafe project selector.")
        raw = _regular(self.selector).decode("utf-8").removesuffix("\n")
        pin = self.retained(Path(raw).name)
        if raw != str(pin):
            raise SelectionError("Invalid snapshot selector.")
        return pin

    def retained(self, digest: str) -> Path:
        """Verify a historical snapshot without moving the default selector."""
        profile = self._profile()
        if not re.fullmatch(r"[a-f0-9]{40}(?:[a-f0-9]{24})?", digest):
            raise SelectionError("Invalid snapshot identity.")
        if profile["source"] == "tracked":
            tracker = self.tracker()
            pin = tracker._root() / digest
            tracker._check_root(pin.parent)
            tracker.verify_snapshot(
                pin, tracking._blobs(Path(profile["repo"]), digest), self.identity
            )
        elif profile["source"] == "local":
            pin = self.history / digest
            _private(self.history)
            if _digest(_read_local(pin, None)) != digest or _identity(pin) != self.identity:
                raise SelectionError("Modified configuration history.")
        else:
            raise SelectionError("Unknown configuration source.")
        return pin

    def report(self, pin: Path) -> dict:
        profile = self._profile()
        return dict(
            project=self.identity,
            source=profile["source"],
            config_dir=str(pin),
            snapshot=pin.name,
            shared_fleet="shared_fleet" in profile,
            policy_hash=hashlib.sha256(_regular(_fleet(pin))).hexdigest(),
        )

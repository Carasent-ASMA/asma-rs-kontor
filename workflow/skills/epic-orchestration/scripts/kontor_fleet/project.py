"""Select one project's configuration independently of all other checkouts.

A source is a complete project folder. Only the fleet document can be shared,
and only by explicit enrollment. Local input is pinned before first use. No
runtime authority, account state or machine credentials are copied from peers.
"""

from __future__ import annotations

import contextlib
import errno
import hashlib
import os
import re
import stat
import sys
import tempfile
import unicodedata
from collections.abc import Callable
from pathlib import Path

from . import direct, guidance, registration, tracking
from .tracking import SelectionError

ENTRY = Path("orchestration/orchestration.yml")
_SNAPSHOT_OWNER_REASON = (
    "The project folder of this saved snapshot cannot be found or read; "
    "name the present configuration folder with --config-dir."
)


class OtherConfiguration(SelectionError):
    """The project identity is registered to another configuration directory."""


class Unregistered(SelectionError):
    """No verified local project registration is available."""


class TrackedOnly(Unregistered):
    """Local selection cannot substitute another source for tracked projects."""


def _folder(path: Path) -> Path:
    if not path.is_absolute():
        raise SelectionError("Expected an existing absolute directory without links.")
    try:
        resolved = path.resolve(strict=True)
    except OSError as error:
        raise direct._error_with_path(error, path)
    if resolved != path:
        raise SelectionError("Expected an existing absolute directory without links.")
    try:
        info = path.stat()
    except OSError as error:
        raise direct._error_with_path(error, path)
    if not stat.S_ISDIR(info.st_mode):
        raise SelectionError("Expected an existing absolute directory without links.")
    return path


def physical_folder(path: Path) -> Path:
    """Keep link checks strict and store the spelling used by the filesystem."""
    _folder(path)
    if sys.platform != "darwin":
        return path
    import fcntl

    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        raw = fcntl.fcntl(fd, fcntl.F_GETPATH, bytes(1024))
        actual = _folder(Path(os.fsdecode(raw.split(bytes(1), 1)[0])))
        if not os.path.samestat(os.fstat(fd), actual.stat()):
            raise SelectionError("Configuration directory changed during selection.")
        return actual
    finally:
        os.close(fd)


def _unavailable_scope(path: Path) -> Path:
    """Keep the spelling of the nearest accessible parent, never follow links."""
    if sys.platform == "darwin":
        for parent in path.parents:
            try:
                return physical_folder(parent) / path.relative_to(parent)
            except (OSError, SelectionError, RuntimeError):
                continue
    return path


def _record_folder(path: Path) -> Path:
    try:
        return physical_folder(path)
    except FileNotFoundError:
        return path


def _same_folder(left: Path, right: Path) -> bool:
    try:
        return left == right or left.samefile(right)
    except (FileNotFoundError, NotADirectoryError, PermissionError):
        # An unreachable old location cannot identify a separate live
        # directory. The literal path comparison still reserves that name.
        return False
    except OSError as exc:
        # A link cycle also has no reachable target. Keep unexpected I/O
        # errors fatal so an uncertain comparison cannot transfer ownership.
        if exc.errno != errno.ELOOP:
            raise
        return False


def _lstat_optional(path: Path) -> os.stat_result | None:
    """Return lstat metadata, or None only for a proven missing path."""
    try:
        return path.lstat()
    except FileNotFoundError:
        return None
    except OSError as error:
        raise direct._error_with_path(error, path)


def _committed_record(path: Path, expected: dict) -> bool:
    try:
        return registration.read(path) == expected
    except (OSError, ValueError):
        return False


_RETIRED = (
    "Unidentified selector state. Keep consumers stopped. If this identity was "
    "retired, verify its original backup and restore only its source.json to "
    "the original empty location. Preserve the selector and history."
)
_ACTIVE_BIND = (
    "The new configuration is active. Repeat the binding command to finish the selector update."
)
_ACTIVE_SELECTION = (
    "The new configuration is active, but the selector update did not complete. "
    "Run the same command again to finish it."
)
_PENDING_BIND = (
    "An earlier binding still has an interrupted pending publication. Finish it before "
    "changing the binding: restore the registered folder path and exact configuration, "
    "including any recorded shared fleet, then repeat the matching binding command or "
    "run kontor fleet show --sync. A folder that moved must be moved back to its "
    "registered path first; show --sync from the new path does not finish it. The "
    "record, selector and earlier snapshots are kept. If the saved snapshot is present "
    "but unsafe, modified or damaged, inspect it and move it aside first."
)


def _recovery(records: list[Path]) -> str:
    return (
        " Verify the previous owner before changing anything. With all consumers stopped, "
        "move only the confirmed stale source.json to a new private backup outside projects. "
        "Keep the selector and history. Verify the intended binding or followed release "
        "in its workspace before restarting. If verification fails, restore the record "
        "without overwriting another file. Candidate records: " + ", ".join(map(str, records))
    )


def _regular(path: Path) -> bytes:
    try:
        resolved = path.resolve(strict=True)
    except OSError as error:
        raise direct._error_with_path(error, path)
    if resolved != path:
        raise SelectionError("Invalid configuration input.")
    try:
        info = path.stat()
    except OSError as error:
        raise direct._error_with_path(error, path)
    if info.st_size > 4 * 1024 * 1024:
        raise SelectionError("Invalid configuration input.")
    try:
        lstat_info = path.lstat()
    except OSError as error:
        raise direct._error_with_path(error, path)
    if not stat.S_ISREG(lstat_info.st_mode):
        raise SelectionError("Expected a regular configuration file.")
    try:
        return path.read_bytes()
    except OSError as error:
        raise direct._error_with_path(error, path)


def _yaml(data: bytes) -> dict:
    try:
        return direct._mapping(direct.load_settings(data))
    except direct.yaml.YAMLError:
        raise SelectionError("Invalid YAML configuration.") from None


def _fleet(root: Path) -> Path:
    entry = direct.load_entry(_regular(root / ENTRY))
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
    direct.team_descriptions(policy)
    return guidance._config(root, include_settings=True)[0]


def _read_local(root: Path, shared: Path | None, *, retained: bool = False) -> dict[Path, bytes]:
    """Host mapping and the live goal editor preference stay outside new snapshots."""
    _folder(root)
    data = {}
    fleet = _fleet(root).relative_to(root)

    def walk(folder: Path, prefix: Path) -> None:
        try:
            with os.scandir(folder) as entries:
                names = sorted(entry.name for entry in entries)
        except OSError as error:
            raise direct._error_with_path(error, folder)
        for entry_name in names:
            path = folder / entry_name
            name = prefix / entry_name
            try:
                info = path.lstat()
            except OSError as error:
                raise direct._error_with_path(error, path)
            if stat.S_ISLNK(info.st_mode):
                raise SelectionError("Linked configuration entry.")
            if stat.S_ISDIR(info.st_mode):
                walk(path, name)
            elif name.suffix not in {".yaml", ".yml"} or name == Path("host.yml"):
                continue
            else:
                if not retained and name != fleet and name == Path("orchestration/goals.yml"):
                    continue
                data[name] = _regular(
                    shared if shared is not None and name == fleet else path
                )

    walk(root, Path())
    return data


def _digest(files: dict[Path, bytes]) -> str:
    return guidance._hash({str(k): hashlib.sha256(v).hexdigest() for k, v in files.items()})


def _matches_local_snapshot(
    config: Path, shared: Path | None, snapshot: str
) -> bool:
    """Whether current bytes match a saved local digest, including legacy goal snapshots.

    Older readers kept orchestration/goals.yml inside the snapshot digest; new
    snapshots exclude that live editor preference. An unchanged legacy selection
    stays valid, while a change to its saved files still counts as an edit.
    """
    if _digest(_read_local(config, shared)) == snapshot:
        return True
    if not os.path.lexists(config / "orchestration/goals.yml"):
        return False
    return _digest(_read_local(config, shared, retained=True)) == snapshot


def _private(path: Path) -> None:
    _folder(path)
    info = path.lstat()
    if info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise SelectionError("Expected private project state.")


def _state_root() -> Path:
    xdg = os.environ.get("XDG_STATE_HOME")
    if xdg:
        root = Path(xdg)
        if not root.is_absolute():
            raise SelectionError("XDG_STATE_HOME must be an absolute path.")
    else:
        home = os.environ.get("HOME")
        if not home or not Path(home).is_absolute():
            raise SelectionError("HOME must be an absolute path.")
        root = Path(home) / ".local/state"
    try:
        info = root.stat()
    except FileNotFoundError:
        if xdg:
            raise SelectionError(f"Project state root is missing: {root}") from None
        return root
    except OSError:
        raise SelectionError(f"Project state root cannot be read: {root}") from None
    if not stat.S_ISDIR(info.st_mode):
        raise SelectionError(f"Project state root is not a directory: {root}")
    try:
        descriptor = os.open(root, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
        os.close(descriptor)
    except OSError:
        raise SelectionError(f"Project state root cannot be read: {root}") from None
    return root


def _catalog_name(project: dict) -> str | None:
    catalog = project.get("repository_catalog")
    if not isinstance(catalog, str):
        return None
    if (
        not catalog.strip()
        or catalog.startswith("/")
        or catalog.endswith("/")
        or "\\" in catalog
        or any(
            ord(character) < 32
            or ord(character) == 127
            or unicodedata.category(character) == "Cc"
            for character in catalog
        )
    ):
        return None
    parts = catalog.split("/")
    if not parts or any(part in ("", ".", "..") for part in parts):
        return None
    return catalog.strip()


def _entry_identity(folder: Path) -> str:
    """The project identity from the entry alone, matching the Rust resolver."""
    try:
        entry = direct.load_entry(_regular(folder / ENTRY))
        version = entry.get("schema_version")
        if type(version) is not int or version != 1:
            raise ValueError("unsupported orchestration schema_version")
        project = direct._mapping(entry.get("project"))
        key = project.get("key")
        roots = direct._mapping(project.get("resource_roots"))
        if (
            not isinstance(key, str)
            or not key.strip()
            or not roots
            or not all(
                isinstance(name, str)
                and name.strip()
                and isinstance(value, str)
                and value.strip()
                for name, value in roots.items()
            )
        ):
            raise ValueError("missing project identity")
        return guidance._hash({"key": key, "resource_roots": dict(roots)})
    except (OSError, ValueError) as problem:
        reason = str(problem) or "invalid project entry"
        raise SelectionError(
            f"Registered project config folder cannot be verified: {folder}: {reason}"
        ) from None


def verified_config_folder(folder: Path) -> Path:
    """Resolve an explicit consumer override without reading machine state."""
    folder = physical_folder(folder)
    _entry_identity(folder)
    return folder


def _workspace_root(folder: Path) -> Path | None:
    try:
        entry = direct.load_entry(_regular(folder / ENTRY))
        project = direct._mapping(entry.get("project"))
    except (OSError, ValueError):
        return None
    catalog = _catalog_name(project)
    if catalog is None:
        return None
    for ancestor in (folder, *folder.parents):
        if (ancestor / catalog).is_file():
            return ancestor
    return None


def enrolled(*, published: tuple[Path, Path] | None = None, task: bool = False) -> Path:
    """The verified local project folder registered on this computer.

    Missing registrations still count toward ambiguity. Only a positive
    workspace match can select another project while a folder is absent.
    Malformed and linked records refuse selection. Unavailable tracked paths reserve their own scope.
    """
    found: set[Path] = set()
    missing: set[Path] = set()
    tracked: dict[Path, set[str]] = {}
    changed: set[Path] = set()
    misplaced: list[tuple[Path, Path]] = []
    records: dict[Path, list[Path]] = {}
    projects = _state_root() / "kontor/projects"
    try:
        entries = sorted(projects.iterdir())
    except FileNotFoundError:
        entries = []
    for directory in entries:
        if directory.is_symlink():
            raise SelectionError(f"Linked project registration: {directory}")
        record = directory / "source.json"
        if not directory.is_dir() or not os.path.lexists(record):
            continue
        value = registration.read(record)
        folder = Path(value["config_dir"])
        if not registration.matches_identity_directory(record, value):
            try:
                scope = physical_folder(folder)
            except (OSError, SelectionError, RuntimeError):
                scope = _unavailable_scope(folder)
            misplaced.append((scope, record))
            changed.add(scope)
            records.setdefault(scope, []).append(record)
            continue
        if value["source"] != "local":
            try:
                folder = physical_folder(folder)
            except FileNotFoundError:
                folder = _unavailable_scope(folder)
            except (OSError, SelectionError, RuntimeError):
                # Never select a tracked path. Keep the recorded location
                # as an unavailable scope even if it is now a link.
                missing.add(_unavailable_scope(folder))
                continue
            records.setdefault(folder, []).append(record)
            tracked.setdefault(folder, set()).add(value["project"])
            continue
        try:
            info = folder.lstat()
        except FileNotFoundError:
            missing.add(_unavailable_scope(folder))
            continue
        except OSError:
            raise SelectionError(
                f"Registered project config folder cannot be read: {folder}"
            ) from None
        if stat.S_ISLNK(info.st_mode):
            raise SelectionError(f"Registered project config folder is a link: {folder}")
        if not stat.S_ISDIR(info.st_mode):
            raise SelectionError(
                f"Registered project config folder is not a directory: {folder}"
            )
        try:
            resolved = folder.resolve(strict=True)
        except (OSError, ValueError):
            raise SelectionError(
                f"Registered project config folder cannot be read: {folder}"
            ) from None
        if resolved != folder:
            raise SelectionError(
                f"Registered project config folder does not match its recorded path: {folder}"
            )
        folder = physical_folder(folder)
        records.setdefault(folder, []).append(record)
        if _entry_identity(folder) != value["project"]:
            changed.add(folder)
            continue
        found.add(folder)
    # Keep conflicting records intact. None of their owners can establish
    # an automatic default, even if one agrees with the current file.
    found.difference_update(changed, tracked)
    conflicts_at = changed | {path for path, owners in records.items() if len(owners) > 1}
    advice = _recovery([r for path in sorted(conflicts_at) for r in records[path]]) if conflicts_at else ""
    if not found and published is None:
        if misplaced:
            candidates = sorted(record for _, record in misplaced)
            raise SelectionError(
                "Project record folder does not match the selected project identity: "
                + str(candidates[0])
                + _recovery(candidates)
            )
        if changed:
            raise SelectionError(
                f"Project record does not match the selected project: {min(changed)}" + advice
            )
        if missing:
            paths = ", ".join(str(path) for path in sorted(missing))
            raise SelectionError(f"Registered project config folder is missing: {paths}")
        if tracked:
            raise TrackedOnly("Tracked project present. Choose the folder with --config-dir." + advice)
        raise Unregistered(
            "This computer has no registered private folders. Choose one with --config-dir."
        )
    unavailable = missing | changed | tracked.keys()
    # A verified release belongs to its source repository, never the
    # snapshot cache. Count it before applying the single-folder shortcut.
    release = None
    if published is not None:
        repo, pin = published
        identity = _entry_identity(pin)
        same = [folder for folder in found if _entry_identity(folder) == identity]
        if len(same) > 1:
            raise SelectionError("Ambiguous registrations for the published project.")
        release = pin if task or not same else same[0]
        if not same:
            found.add(pin)
    if len(found) == 1 and not unavailable:
        return release or next(iter(found))
    detail = ""
    if unavailable:
        detail = ". Unavailable or tracked: " + ", ".join(map(str, sorted(unavailable))) + advice
    cwd = Path.cwd().resolve()
    matches: list[tuple[int, Path]] = []
    if published is not None and release is not None and cwd.is_relative_to(repo):
        matches.append((len(repo.parts), release))
    for folder in sorted(found):
        if published is not None and folder == pin:
            continue
        root = _workspace_root(folder)
        if root is not None and cwd.is_relative_to(root):
            target = release if published is not None and folder in same else folder
            matches.append((len(root.parts), target or folder))
    if matches:
        deepest = max(depth for depth, _ in matches)
        best = sorted({folder for depth, folder in matches if depth == deepest})
        if len(best) == 1:
            # An offline folder may be several levels below its catalog.
            # Never infer the scope from just the immediate parent.
            root = Path(*cwd.parts[:deepest])
            # The tracked source of this verified release is the same
            # project. A missing or unrelated nested project still blocks.
            conflicts = {path for path in unavailable if path.is_relative_to(root) and path != best[0]}
            if published is not None and best[0] == pin and root == repo:
                conflicts = {
                    path for path in conflicts
                    if path in missing or path in changed or tracked.get(path) != {identity}
                }
            if conflicts:
                if not advice and published is not None:
                    blocked = [r for path in sorted(conflicts) for r in records.get(path, [])]
                    if blocked:
                        detail += _recovery(blocked)
                raise SelectionError("Matching project unavailable. Choose one with --config-dir" + detail)
            return best[0]
    if published is not None:
        raise SelectionError(
            "Conflicting published and local projects. Run inside the matching workspace" + (detail or ".")
        )
    choices = ", ".join(str(folder) for folder in sorted(found))
    raise SelectionError(
        f"This computer has {len(found)} registered private folders. "
        f"Choose one with --config-dir: {choices}{detail}"
    )


def registered_local_folder(folder: Path) -> Path | None:
    """Return the verified physical folder when it is a local registered project.

    Unlike ``enrolled`` this checks one named folder without consulting the
    working directory or making a multiple-registration choice. It never
    writes state or repairs a record.
    """
    try:
        project = Project(folder, create_state=False)
        profile = project._profile()
    except (OSError, ValueError, SelectionError, RuntimeError):
        return None
    if profile.get("source") != "local":
        return None
    if not registration.matches_identity_directory(project.record, profile):
        return None
    return project.config


class Project:
    """One private selector per established identity. Never infer from cwd."""

    def __init__(self, config_dir: Path, *, create_state: bool = True):
        self.config = physical_folder(config_dir)
        self.identity = _identity(self.config)
        root = _state_root()
        # A machine may mount its existing XDG state via a home-directory alias.
        # Resolve that root once. Never create the mount or follow a project link.
        if create_state and not root.exists() and not os.environ.get("XDG_STATE_HOME"):
            home = Path(os.environ["HOME"]).resolve(strict=True)
            if root.resolve().is_relative_to(home):
                root.mkdir(mode=0o700, parents=True, exist_ok=True)
        root = root.resolve(strict=True)
        self.state = root / "kontor/projects" / self.identity
        if self.state.resolve() != self.state:
            raise SelectionError("Linked project state.")
        physical_state = physical_folder(root) / "kontor/projects" / self.identity
        if (
            physical_state.is_relative_to(self.config)
            or self.config.is_relative_to(physical_state)
        ):
            raise SelectionError("Keep project state outside the configuration.")
        self.record = self.state / "source.json"
        self.selector = self.state / "selected"
        self.history = self.state / "history"

    @classmethod
    def snapshot_owner(cls, folder: Path) -> Project | None:
        """Return the registered owner of a saved snapshot, refusing other state folders."""
        try:
            root = _state_root().resolve(strict=True)
        except FileNotFoundError:
            return None
        projects = physical_folder(root) / "kontor/projects"
        if not folder.is_relative_to(projects):
            # A pin can keep a different but equivalent spelling of the same
            # state root (case, Unicode form or macOS data volume). Match only
            # that exact projects prefix physically, never a link or another root.
            if not folder.is_absolute() or folder.parts[-5:-3] != ("kontor", "projects"):
                return None
            supplied = folder.parents[2]
            try:
                if not supplied.samefile(projects):
                    return None
            except OSError:
                return None
            _folder(folder)
            folder = projects / folder.relative_to(supplied)
            _folder(folder)
        relative = folder.relative_to(projects)
        if len(relative.parts) != 3 or relative.parts[1] not in ("history", "releases"):
            raise SelectionError("Keep project state outside the configuration.")
        state = projects / relative.parts[0]
        _private(state)
        record = state / "source.json"
        try:
            if not (record.exists() or record.is_symlink()):
                raise FileNotFoundError
            value, _ = guidance._json(record)
            owner = cls(Path(guidance._text(value.get("config_dir"))), create_state=False)
        except (OSError, ValueError):
            raise SelectionError(_SNAPSHOT_OWNER_REASON) from None
        if not _same_folder(owner.state, state):
            raise SelectionError("This folder belongs to another project.")
        try:
            owner._profile()
        except (OSError, ValueError):
            raise SelectionError(_SNAPSHOT_OWNER_REASON) from None
        try:
            retained = owner.retained(folder.name)
        except (OSError, guidance.GuidanceError):
            raise SelectionError(_SNAPSHOT_OWNER_REASON) from None
        if not _same_folder(retained, folder):
            raise SelectionError("This folder is not a retained snapshot.")
        return owner

    def _raw_profile(
        self, *, replacing_local: bool = False, repair_legacy_note: bool = False
    ) -> dict:
        _private(self.state)
        value = registration.read(self.record, repair_legacy_note=repair_legacy_note)
        legacy = registration.is_legacy(value)
        stored_folder = value["config_dir"]
        try:
            canonical = str(_record_folder(Path(stored_folder)))
        except (OSError, SelectionError, RuntimeError):
            if not replacing_local or value["source"] != "local" or stored_folder == str(self.config):
                raise
            # The old path supplies no authority. An explicit rebind still
            # requires the same registered identity and a verified new path.
        else:
            value["config_dir"] = canonical
            if legacy and value["source"] == "local" and stored_folder != canonical:
                value[registration.LEGACY_WATCH_CONFIG_DIR] = stored_folder
        if value["source"] == "tracked" and "repo" in value:
            value["repo"] = str(_record_folder(Path(value["repo"])))
        return value

    def _profile(self) -> dict:
        value = self._raw_profile()
        if value.get("config_dir") != str(self.config) or value.get("project") != self.identity:
            raise OtherConfiguration("This identity belongs to another configuration directory.")
        return value

    def _pending_record_unchanged(
        self, existing: dict, source: dict, *, replacing_local: bool
    ) -> bool:
        """Revalidate a pending record physically; any race or binding change holds."""
        try:
            current = self._raw_profile(
                replacing_local=replacing_local, repair_legacy_note=True
            )
            raw = registration.read(self.record)
        except SelectionError:
            return False
        if current != existing or not registration.same_binding(current, source):
            return False
        if current.get("config_dir") != str(self.config):
            return False
        if current.get("pending_snapshot") != existing.get("pending_snapshot"):
            return False
        if not _same_folder(Path(raw["config_dir"]), self.config):
            return False

        def normalized(value: dict) -> dict:
            candidate = registration.with_version(value)
            candidate["config_dir"] = str(self.config)
            return candidate

        return normalized(raw) == normalized(current)

    def tracker(self, *, before_select: Callable[[Path], None] | None = None) -> tracking.Tracker:
        conf = self._profile()
        if conf["source"] != "tracked":
            raise SelectionError("Git tracking requires a repository binding.")

        return tracking.Tracker(
            self.selector,
            _identity,
            _fleet,
            conf["branch"],
            conf["config_path"],
            self._profile,
            before_select=before_select,
        )

    def bind(
        self,
        *,
        repo: Path | None = None,
        branch: str = "master",
        shared: Path | None = None,
        rebind: bool = False,
    ) -> Path:
        """Enroll once. A changed binding requires an explicit ``rebind``."""
        if shared is not None:
            if (
                repo is not None
                or not shared.is_absolute()
                or shared.suffix not in {".yaml", ".yml"}
            ):
                raise SelectionError("A shared fleet needs an explicit local YAML source.")
            _regular(shared)
        tracking._private_makedirs(self.state)
        _private(self.state)
        source = dict(
            schema_version=registration.SCHEMA_VERSION,
            config_dir=str(self.config),
            project=self.identity,
            source="tracked" if repo else "local",
        )
        if repo:
            repo = physical_folder(repo)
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
        registration.validate(source)
        # Serialize enrollment separately from the selector lock taken by follow.
        lock = self.state / "enrollment"
        lock.mkdir(mode=0o700, exist_ok=True)
        _private(lock)
        # Serialize the ownership check across identities as well as
        # across writers for this project. Rebinding can move a project,
        # but never transfers another project's folder or its history.
        with tracking.selection_lock(self.state), tracking.selection_lock(lock / "lock"):
            for directory in self.state.parent.iterdir():
                other = directory / "source.json"
                if directory == self.state or not os.path.lexists(other):
                    continue
                if _same_folder(Path(registration.read(other)["config_dir"]), self.config):
                    raise OtherConfiguration(
                        "This folder belongs to another project. Keep both projects in "
                        "separate workspaces or recover the previous registration." + _recovery([other])
                    )
            created = not os.path.lexists(self.record)
            if not repo:
                try:
                    return self._bind_local(source, created, rebind)
                except tracking.SelectionPublished as exc:
                    raise SelectionError(_ACTIVE_BIND) from exc
            previous_bytes = None
            if not created:
                existing = self._raw_profile()
                if existing.get("project") != self.identity:
                    raise OtherConfiguration(
                        "This identity belongs to another configuration directory."
                    )
                if not registration.same_binding(existing, source):
                    if not rebind:
                        raise SelectionError(
                            "An existing project binding cannot be silently replaced. "
                            "Pass --rebind to replace it explicitly."
                        )
                    raise SelectionError("A tracked source change requires a separate verified enrollment.")
                elif registration.is_legacy(existing) or existing != registration.read(self.record):
                    previous_bytes = self.record.read_bytes()
                    upgraded = registration.with_version(existing)
                    try:
                        registration.write(self.record, upgraded)
                    except (OSError, SelectionError) as exc:
                        if _committed_record(self.record, upgraded):
                            raise SelectionError(_ACTIVE_BIND) from exc
                        raise
            else:
                if os.path.lexists(self.selector) or os.path.lexists(
                    self.state / "releases/follow.json"
                ):
                    raise SelectionError(_RETIRED)
                try:
                    registration.write(self.record, source)
                except (OSError, SelectionError) as exc:
                    if _committed_record(self.record, source):
                        raise SelectionError(_ACTIVE_BIND) from exc
                    raise
            try:
                if repo:
                    tracker = self.tracker()
                    if not os.path.lexists(tracker.selector) and not os.path.lexists(
                        self.state / "releases/follow.json"
                    ):
                        return tracker.follow(repo, self.config)
                    return self.current(force=True, _from_bind=True)
                return self.current(force=True, _from_bind=True)
            except tracking.SelectionPublished as exc:
                raise SelectionError(_ACTIVE_BIND) from exc
            except (OSError, ValueError):
                try:
                    if previous_bytes is not None and os.path.lexists(self.record):
                        registration.write_bytes(self.record, previous_bytes)
                    elif (
                        created
                        and not os.path.lexists(self.selector)
                        and not os.path.lexists(self.state / "releases/follow.json")
                        and self._raw_profile() == source
                    ):
                        self.record.unlink()
                except (OSError, ValueError):
                    pass
                raise

    def _bind_local(self, source: dict, created: bool, rebind: bool) -> Path:
        """Validate privately, then commit the binding and snapshot together."""
        with tracking.selection_lock(self.selector):
            record_source = source
            if created:
                if os.path.lexists(self.selector) or os.path.lexists(self.state / "releases/follow.json"):
                    raise SelectionError(_RETIRED)
            else:
                existing = self._raw_profile(
                    replacing_local=rebind, repair_legacy_note=True
                )
                if existing["project"] != self.identity:
                    raise OtherConfiguration("This identity belongs to another configuration directory.")
                if not registration.same_binding(existing, source):
                    if not rebind:
                        raise SelectionError(
                            "An existing project binding cannot be silently replaced. "
                            "Pass --rebind to replace it explicitly."
                        )
                    if existing["source"] != "local":
                        raise SelectionError("A tracked source requires a separate verified enrollment.")
                    if "pending_snapshot" in existing:
                        raise SelectionError(_PENDING_BIND)
                else:
                    if "pending_snapshot" in existing:
                        if self._pending_record_unchanged(
                            existing, source, replacing_local=rebind
                        ):
                            return self.current(
                                force=True, _locked=True, _from_bind=True
                            )
                        raise SelectionError(_PENDING_BIND)
                    legacy_valid = True
                    if (
                        existing["source"] == "local"
                        and registration.LEGACY_WATCH_CONFIG_DIR in existing
                    ):
                        try:
                            self._legacy_watch_folder(existing)
                        except SelectionError:
                            legacy_valid = False
                        else:
                            record_source = dict(
                                source,
                                **{
                                    registration.LEGACY_WATCH_CONFIG_DIR: existing[
                                        registration.LEGACY_WATCH_CONFIG_DIR
                                    ]
                                },
                            )
                    if legacy_valid and not registration.is_legacy(existing):
                        try:
                            unchanged = existing == registration.read(self.record)
                        except SelectionError:
                            unchanged = False
                        if unchanged:
                            return self.current(
                                force=True, _locked=True, _from_bind=True
                            )
            if os.path.lexists(self.selector):
                _regular(self.selector)
            pin = self._local_pin(source)
            # source.json is the commit point. Until its compatibility mirror
            # is durable, every reader can recover the selected pin here.
            pending = dict(record_source, pending_snapshot=pin.name)
            try:
                registration.write(self.record, pending)
            except (OSError, SelectionError) as exc:
                try:
                    active = registration.read(self.record) == registration.with_version(
                        registration.validate(pending)
                    )
                except (OSError, ValueError):
                    active = False
                if active:
                    raise SelectionError(_ACTIVE_BIND) from exc
                raise
            try:
                self._finish_publication(record_source, pin)
            except (OSError, SelectionError) as exc:
                raise SelectionError(_ACTIVE_BIND) from exc
            return pin

    def _finish_publication(self, source: dict, pin: Path) -> None:
        """Idempotently complete an interrupted publish under the selector lock."""
        if os.path.lexists(self.selector):
            _regular(self.selector)
        tracking.write_selection(self.selector, pin)
        registration.write(self.record, registration.binding(source))

    def current(
        self, *, force: bool = False, before_select: Callable[[Path], None] | None = None,
        _locked: bool = False, _from_bind: bool = False,
    ) -> Path:
        """Admit the request under the selector lock, before publishing its selection."""
        if before_select is not None and not force:
            raise SelectionError("An admission requires a fresh source.")
        source = self._profile()
        if source["source"] == "tracked":
            tracker = self.tracker(before_select=before_select)
            if force:
                try:
                    saved = tracker.saved_selection(tracker._root())
                except SelectionError:
                    if tracker._selector_missing():
                        return tracker.refresh(force=True)
                    raise
                return tracker.refresh(saved, force=force)
            saved = tracker.saved_selection(tracker._root())
            return tracker.refresh(saved, force=force)
        if source["source"] != "local":
            raise SelectionError("Unknown configuration source.")
        lock = contextlib.nullcontext() if _locked else tracking.selection_lock(self.selector)
        with lock:
            if self._profile() != source:
                raise SelectionError("Binding changed during selection.")
            committed = None
            if "pending_snapshot" in source:
                committed = self._complete_pending(source, from_bind=_from_bind)
                source = registration.binding(source)
            if committed is not None:
                shared = Path(source["shared_fleet"]) if "shared_fleet" in source else None
                if _matches_local_snapshot(self.config, shared, committed.name):
                    pin = committed
                else:
                    pin = self._local_pin(source)
            else:
                pin = self._local_pin(source)
            if before_select is not None:
                before_select(pin)
            if committed is None or pin != committed:
                if os.path.lexists(self.selector):
                    _regular(self.selector)
                try:
                    tracking.write_selection(self.selector, pin)
                except tracking.SelectionPublished as exc:
                    if _from_bind:
                        raise SelectionError(_ACTIVE_BIND) from exc
                    raise
            return pin

    def check_pending(self) -> Path | None:
        """Validate a pending local publication without writing or repairing state."""
        source = self._profile()
        if source["source"] != "local" or "pending_snapshot" not in source:
            return None
        digest = source["pending_snapshot"]
        self._existing_history()
        pin = self.history / digest
        if _lstat_optional(pin) is not None:
            return self._retained(digest, source)
        self._pending_files(source, digest)
        if self._profile() != source:
            raise SelectionError("Binding changed during selection.")
        return None

    def recover_pending(self, *, _locked: bool = False) -> Path | None:
        """Finish an interrupted local pending publication under the selection lock."""
        source = self._profile()
        if source["source"] != "local" or "pending_snapshot" not in source:
            return None
        lock = contextlib.nullcontext() if _locked else tracking.selection_lock(self.selector)
        with lock:
            if self._profile() != source:
                raise SelectionError("Binding changed during selection.")
            committed = self._complete_pending(source, from_bind=False, precheck=True)
            return committed

    def _complete_pending(
        self, source: dict, *, from_bind: bool, precheck: bool = False
    ) -> Path:
        """Recover and publish one verified pending selection."""
        shared = Path(source["shared_fleet"]) if "shared_fleet" in source else None
        _read_local(self.config, shared)
        committed = self._pending_pin(source)
        try:
            self._finish_publication(source, committed)
        except tracking.SelectionPublished as exc:
            if from_bind:
                raise SelectionError(_ACTIVE_BIND) from exc
            raise
        except (OSError, ValueError) as exc:
            if precheck:
                raise
            raise SelectionError(
                _ACTIVE_BIND if from_bind else _ACTIVE_SELECTION
            ) from exc
        return committed

    def _existing_history(self) -> None:
        """Require the proven private history folder without creating or healing it."""
        try:
            info = self.history.lstat()
        except FileNotFoundError:
            raise SelectionError(
                f"Project history is missing at {self.history}."
            ) from None
        except OSError as error:
            raise direct._error_with_path(error, self.history)
        if stat.S_ISLNK(info.st_mode):
            raise SelectionError(
                f"Linked configuration history preserved at {self.history}. "
                "Restore the existing private history folder or inspect the link; "
                "registration and earlier snapshots are kept."
            )
        if not stat.S_ISDIR(info.st_mode):
            raise SelectionError(
                f"Project history is not a directory at {self.history}."
            )
        try:
            resolved = self.history.resolve(strict=True)
        except FileNotFoundError:
            raise SelectionError(
                f"Project history is missing at {self.history}."
            ) from None
        except OSError as error:
            raise direct._error_with_path(error, self.history)
        if resolved != self.history:
            raise SelectionError(
                f"Linked configuration history preserved at {self.history}. "
                "Restore the existing private history folder or inspect the link; "
                "registration and earlier snapshots are kept."
            )
        if info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise SelectionError("Expected private project state.")

    def _pending_files(
        self, source: dict, pending: str
    ) -> tuple[dict[Path, bytes], Path | None]:
        shared = Path(source["shared_fleet"]) if "shared_fleet" in source else None
        files = _read_local(self.config, shared)
        if _digest(files) == pending:
            return files, shared
        # A pending publication written by an older reader may include the
        # root goals.yml in its digest. Recover only when the exact unchanged
        # bytes still prove that legacy digest; edited input stays refused.
        legacy = _read_local(self.config, shared, retained=True)
        if _digest(legacy) == pending:
            return legacy, shared
        raise SelectionError(
            f"Pending saved snapshot is missing at {self.history / pending} and "
            "the configuration changed before publication finished. Restore the "
            "exact configuration that matches the pending snapshot and retry the "
            "binding command or show --sync; registration, selector and earlier "
            "snapshots are kept."
        )

    def _pending_pin(self, source: dict) -> Path:
        """Recover only a genuinely missing pending digest on a write path under lock."""
        if self._profile() != source:
            raise SelectionError("Binding changed during selection.")
        digest = source["pending_snapshot"]
        self._existing_history()
        pin = self.history / digest
        if _lstat_optional(pin) is not None:
            return self._retained(digest, source)
        result = self._local_pin(source, pending=digest)
        if self._profile() != source:
            raise SelectionError("Binding changed during selection.")
        return result

    def _local_pin(self, source: dict, *, pending: str | None = None) -> Path:
        if pending is not None:
            self._existing_history()
            files, shared = self._pending_files(source, pending)
            digest = pending
        else:
            shared = Path(source["shared_fleet"]) if "shared_fleet" in source else None
            files = _read_local(self.config, shared)
            digest = _digest(files)
            tracking._private_makedirs(self.history)
            _private(self.history)
        pin = self.history / digest
        present = _lstat_optional(pin) is not None
        if pending is not None and present:
            raise SelectionError(
                f"Saved snapshot appeared during recovery at {pin}. "
                "Inspect it and move it aside before retrying; registration and "
                "earlier snapshots are kept."
            )
        if not present:
            if pending is not None and self._profile() != source:
                raise SelectionError("Binding changed during selection.")
            with tempfile.TemporaryDirectory(dir=self.history) as tmp:
                stage = Path(tmp) / "config"
                tracking._private_makedirs(stage)
                for rel, raw in files.items():
                    dest = stage / rel
                    tracking._private_makedirs(dest.parent)
                    dest.write_bytes(raw)
                    dest.chmod(0o400)
                if _identity(stage) != self.identity:
                    raise SelectionError("Changed project identity.")
                if _lstat_optional(pin) is not None:
                    raise SelectionError(
                        f"Saved snapshot appeared during recovery at {pin}. "
                        "Inspect it and move it aside before retrying; registration and "
                        "earlier snapshots are kept."
                    )
                if pending is not None and self._profile() != source:
                    raise SelectionError("Binding changed during selection.")
                stage.rename(pin)
        retained = Path("orchestration/goals.yml") in files
        if (
            self._retained(digest, source) != pin
            or files != _read_local(self.config, shared, retained=retained)
        ):
            raise SelectionError("Selection changed during snapshot.")
        if self.selector.is_symlink():
            raise SelectionError("Linked selection.")
        return pin

    def selected(self) -> Path:
        """Read the recorded selector without refreshing the source or writing a pin."""
        source = self._profile()
        if "pending_snapshot" in source:
            return self._retained(source["pending_snapshot"], source)
        try:
            info = self.selector.lstat()
        except FileNotFoundError:
            raise SelectionError(
                f"Missing saved selection at {self.selector}. "
                "Check the registered folder before running kontor fleet show --sync."
            ) from None
        if info.st_uid != os.getuid() or info.st_nlink != 1 or info.st_mode & 0o077:
            raise SelectionError("Unsafe project selector.")
        text = _regular(self.selector).decode("utf-8")
        if not text.endswith("\n") or "\n" in text[:-1] or "\r" in text:
            raise SelectionError("Invalid snapshot selector.")
        raw = text[:-1]
        pin = self._retained(Path(raw).name, source)
        candidate = tracking._selector_target(raw)
        if self._profile() != source:
            raise SelectionError("Binding changed during inspection.")
        if (
            candidate is None
            or candidate.name != pin.name
            or not tracking._same_selector(candidate, pin)
        ):
            raise SelectionError("Invalid snapshot selector.")
        return pin

    def retained(self, digest: str) -> Path:
        """Verify a historical snapshot without moving the default selector."""
        return self._retained(digest, self._profile())

    def _retained(self, digest: str, profile: dict) -> Path:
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
            self._existing_history()
            try:
                saved = pin.lstat()
            except FileNotFoundError:
                raise SelectionError(
                    f"Missing saved snapshot at {pin}. Retry the matching binding command "
                    "or show --sync to rebuild a missing pending snapshot; plain reads and "
                    "earlier snapshots do not repair."
                ) from None
            except OSError as error:
                raise direct._error_with_path(error, pin)
            if stat.S_ISLNK(saved.st_mode):
                raise SelectionError(
                    f"Linked configuration history preserved at {pin}. "
                    "Inspect it and move it aside before retrying; registration and "
                    "earlier snapshots are kept."
                )
            if not stat.S_ISDIR(saved.st_mode):
                raise SelectionError(
                    f"Invalid configuration history preserved at {pin}. "
                    "Inspect it and move it aside before retrying; registration and "
                    "earlier snapshots are kept."
                )
            try:
                snapshot_digest = _digest(_read_local(pin, None, retained=True))
                snapshot_identity = _identity(pin)
            except (FileNotFoundError, IsADirectoryError, NotADirectoryError):
                raise SelectionError(
                    f"Modified configuration history preserved at {pin}. "
                    "Inspect it and move it aside before retrying; registration and "
                    "earlier snapshots are kept."
                ) from None
            except SelectionError as error:
                if str(error) == "Linked configuration entry.":
                    raise SelectionError(
                        f"Linked configuration history preserved at {pin}. "
                        "Inspect it and move it aside before retrying; registration and "
                        "earlier snapshots are kept."
                    ) from None
                raise SelectionError(
                    f"Modified configuration history preserved at {pin}. "
                    "Inspect it and move it aside before retrying; registration and "
                    "earlier snapshots are kept."
                ) from None
            except (ValueError, KeyError):
                raise SelectionError(
                    f"Modified configuration history preserved at {pin}. "
                    "Inspect it and move it aside before retrying; registration and "
                    "earlier snapshots are kept."
                ) from None
            if snapshot_digest != digest or snapshot_identity != self.identity:
                raise SelectionError(
                    f"Modified configuration history preserved at {pin}. "
                    "Inspect it and move it aside before retrying; registration and "
                    "earlier snapshots are kept."
                )
        else:
            raise SelectionError("Unknown configuration source.")
        try:
            info = pin.lstat()
        except FileNotFoundError:
            if profile["source"] == "local":
                raise SelectionError(
                    f"Missing saved snapshot at {pin}. Retry the matching binding command "
                    "or show --sync to rebuild a missing pending snapshot; plain reads and "
                    "earlier snapshots do not repair."
                ) from None
            raise
        except OSError as error:
            raise direct._error_with_path(error, pin)
        if info.st_uid != os.getuid() or info.st_mode & 0o022:
            raise SelectionError(
                f"Unsafe saved snapshot preserved at {pin}. "
                "Inspect it and move it aside before retrying; registration, earlier "
                "snapshots and settings are kept."
            )
        return pin

    def check_watch_state(self) -> None:
        """An existing supervisor must still refer to the current runtime's ledger."""
        root = _state_root()
        if root.resolve(strict=True) / "kontor/projects" / self.identity != self.state:
            raise SelectionError("Project state root changed.")
        _private(self.state)

    @staticmethod
    def check_admission(pin: Path) -> None:
        """Respect explicit project stops before a new grant or enrollment."""
        project = direct._mapping(direct.load_entry(_regular(pin / ENTRY))["project"])
        if "capacity" in project:
            limits = direct._mapping(project["capacity"])
            for key in ("max_delivery_seats", "max_parallel_tasks", "start_admission"):
                if type(limits.get(key)) is not int or limits[key] <= 0:
                    raise SelectionError("Project is not admitting new assignments.")
            if limits["start_admission"] > limits["max_parallel_tasks"]:
                raise SelectionError("Invalid project admission limit.")

    def _legacy_watch_folder(self, profile: dict) -> str | None:
        """Prove a migrated spelling still names the one registered folder."""
        if registration.LEGACY_WATCH_CONFIG_DIR not in profile:
            return None
        folder = profile[registration.LEGACY_WATCH_CONFIG_DIR]
        try:
            actual = physical_folder(Path(folder))
        except (OSError, SelectionError, RuntimeError, ValueError):
            raise SelectionError("Legacy watcher configuration folder cannot be verified.") from None
        if actual != self.config:
            raise SelectionError(
                "Legacy watcher configuration folder does not match the registered folder."
            )
        return folder

    def local_watch_origin(self, pin: Path, *, retained: bool) -> str:
        """Verify a local selection without promoting edits or creating snapshots."""
        self.check_watch_state()
        profile = self._profile()
        if profile.get("source") != "local":
            raise SelectionError("Expected a local project.")
        shared = Path(profile["shared_fleet"]) if "shared_fleet" in profile else None
        if shared is not None and (
            not shared.is_absolute() or shared.suffix not in {".yaml", ".yml"}
        ):
            raise SelectionError("Invalid shared fleet source.")
        selected = self.selected()
        if not _same_folder(pin, selected) and (
            not retained or not _same_folder(self.retained(pin.name), pin)
        ):
            raise SelectionError("Expected the selected local snapshot.")
        if (
            not _matches_local_snapshot(self.config, shared, selected.name)
            or self._profile() != profile
            or not _same_folder(self.selected(), selected)
        ):
            raise SelectionError("Local configuration is not the selected snapshot.")
        legacy_folder = self._legacy_watch_folder(profile)
        if legacy_folder is None:
            return guidance._hash(registration.watch_binding(profile))
        return guidance._hash(
            registration.watch_binding(profile, config_dir=legacy_folder)
        )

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

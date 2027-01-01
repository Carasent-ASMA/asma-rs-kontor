"""One tick of a project's independent direct supervisor. Never schedule or launch."""

from __future__ import annotations

import hashlib
import json
import os
import plistlib
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
from collections.abc import Callable
from contextlib import closing
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from functools import partial
from pathlib import Path

from . import direct, dispatch, guidance, project, supervision, tracking
from .project import Project, _same_folder

_AMENDMENT = "DIRECT-SUPERVISION.json"
_SCHEMA = "kontor/direct-supervision@1"
_JOB_SCHEMA = "kontor/direct-supervision@2"
NO_WATCHER = "no watcher is named in direct_delivery.watcher"
NO_GRANT = "no grant is installed"
GRANT_FORMAT = (
    "the installed grant does not fit (another format name); "
    "set direct_delivery.watcher.schema to match it"
)
GRANT_FOLDER = (
    "the installed grant is for another project folder; "
    "authorize recovery again for this folder"
)
GRANT_BINDING = "the installed grant does not include this binding"
ROLE_NOT_WATCHED = "the fleet does not list this role as watched"
WATCH_UNUSABLE = "the watcher cannot supervise this assignment"


def _sentence(reason: str) -> str:
    return reason[0].upper() + reason[1:] + "."


_JOB_ENV = (
    "AUTONOMY_COORDINATOR", "AUTONOMY_DELEGATION", "AUTONOMY_SUPERVISION", "XDG_STATE_HOME", "PATH"
)


def _owned(path: Path, *, private: bool = False) -> None:
    info = path.lstat()
    if (
        info.st_uid != os.getuid()
        or not stat.S_ISREG(info.st_mode)
        or info.st_nlink != 1
        or info.st_mode & (0o077 if private else 0o022)
    ):
        raise ValueError("Unsafe watcher file.")


def _job_report(target: str) -> str:
    try:
        return subprocess.check_output(
            ["/bin/launchctl", "print", target],
            stderr=subprocess.DEVNULL,
            env={"LC_ALL": "C"},
            timeout=3,
            text=True,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise ValueError("Cannot confirm the running project worker.") from exc


@dataclass(frozen=True)
class _Job:
    """Proof of a particular command, distinct from permission to enroll work."""

    digest: str
    launch: Path
    config: Path
    argv: tuple[str, ...]
    environment: dict = field(repr=False)
    resolver: Path

    def check_loaded(self, *, executing: bool) -> None:
        if executing and (
            # Framework Python on macOS can rewrite argv[0] to its internal launcher.
            sys.executable != self.argv[0]
            or tuple(sys.orig_argv[1:]) != self.argv[1:]
            or any(os.environ.get(k) != v for k, v in self.environment.items())
        ):
            raise ValueError("Expected the original project worker invocation.")
        target = f"gui/{os.getuid()}/{self.argv[-1]}"
        report = _job_report(target)
        # Ignore nested processes and the separate inherited and default environments.
        def values(key):
            return re.findall(rf"^\t{key} = (.*)$", report, re.MULTILINE)

        sections = re.findall(r"^\tenvironment = \{\n(.*?)^\t\}$", report, re.MULTILINE | re.DOTALL)
        if len(sections) != 1 or any(
            re.findall(rf"^\t\t{key} => (.*)$", sections[0], re.MULTILINE) != [self.environment[key]]
            for key in _JOB_ENV if key in self.environment
        ):
            raise ValueError("Expected the approved project job environment.")
        expected = "".join(f"\t\t{arg}\n" for arg in self.argv)
        if (
            not report.startswith(target + " = {\n")
            or values("path") != [str(self.launch)]
            or values("program") != [self.argv[0]]
            or re.findall(r"^\targuments = \{\n(.*?)^\t\}$", report, re.MULTILINE | re.DOTALL)
            != [expected]
        ):
            raise ValueError("Missing or changed project job.")
        if executing and (values("state") != ["running"] or values("pid") != [str(os.getpid())]):
            raise ValueError("Expected the registered project worker.")


def _check_resolver(host: Path, resolver: Path) -> None:
    """Recovery invokes bare kontor. A host binding can constrain, never redirect, it."""
    source = host.parent.resolve(strict=True) / host.name
    commands = direct._mapping(project._yaml(project._regular(source)).get("project_cli", {}))
    if "kontor" in commands:
        expected = guidance._text(commands["kontor"])
        if expected != "kontor" and (
            not Path(expected).is_absolute() or not Path(expected).samefile(resolver)
        ):
            raise ValueError("Project worker PATH does not match host.project_cli.kontor.")


def _project_job(launch: Path, raw: bytes, job: dict, config: Path) -> _Job:
    root = Path(__file__).resolve(strict=True).parent
    entry = root / "__main__.py"
    argv = (
        sys.executable, "-I", "-B", str(entry), "--config-dir", str(config),
        "tick", "--label", job["Label"],
    )
    if (
        "Program" in job
        or job.get("Disabled")
        or job["ProgramArguments"] != list(argv)
        or any("\n" in arg or "\r" in arg for arg in argv)
    ):
        raise ValueError("Expected the installed project tick command.")
    env = job["EnvironmentVariables"]
    for key in _JOB_ENV:
        value = guidance._text(env.get(key))
        if "\n" in value or "\r" in value:
            raise ValueError("Invalid project worker environment.")
    if not Path(env["XDG_STATE_HOME"]).is_absolute() or not all(
        Path(part).is_absolute() for part in env["PATH"].split(os.pathsep)
    ):
        raise ValueError("Expected absolute project worker paths.")
    if not all(shutil.which(name, path=env["PATH"]) for name in ("git", "node", "paseo")):
        raise ValueError("Missing project worker dependency.")
    resolver = shutil.which("kontor", path=env["PATH"])
    if not resolver:
        raise ValueError("Missing kontor on the project worker PATH.")
    _owned(entry)
    if not entry.stat().st_size:
        raise ValueError("Missing project worker.")
    runtime = Path(sys.executable).resolve(strict=True)
    files = {}
    for module in root.glob("*.py"):
        _owned(module)
        files[module.name] = hashlib.sha256(module.read_bytes()).hexdigest()
    digest = guidance._hash([
        hashlib.sha256(raw).hexdigest(), str(runtime), sys.version,
        hashlib.sha256(runtime.read_bytes()).hexdigest(), files,
    ])
    return _Job(digest, launch, config, argv, env, Path(resolver))


@dataclass(frozen=True)
class Standing:
    """Live proof supplied by the installed watcher adapter on every authority check."""

    folder: Path
    digest: str
    owner: str
    job: _Job | None = None


@dataclass(frozen=True)
class LaunchAgent:
    """Read the existing job's delegation and checkpoint, without running the job."""

    label: str
    worker: str = "watcher.py"
    holder: str = "programme_coordinator"
    config: Path | None = None

    def __call__(self) -> Standing:
        if not all(
            re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", name) for name in (self.label, self.worker)
        ):
            raise ValueError("Invalid watcher label or filename.")
        launch = Path.home() / "Library/LaunchAgents" / (self.label + ".plist")
        _owned(launch)
        try:
            raw = launch.read_bytes()
            job = plistlib.loads(raw)
            env = job["EnvironmentVariables"]
            base = Path(env["AUTONOMY_DELEGATION"])
            worker = Path(job["ProgramArguments"][-1])
            coordinator = guidance._text(env["AUTONOMY_COORDINATOR"])
            checkpoint = Path(env["AUTONOMY_SUPERVISION"]) / "checkpoint.json"
        except (plistlib.InvalidFileException, TypeError, KeyError, IndexError) as exc:
            raise ValueError("Invalid watcher job.") from exc
        state = Path.home() / ".local/state"
        folder = base.parent.resolve(strict=True)
        if (
            job.get("Label") != self.label
            or not base.is_absolute()
            or base.name != "STANDING-RETRY-DELEGATION.json"
            or not checkpoint.is_absolute()
            or Path(os.environ.get("XDG_STATE_HOME") or state)
            != Path(env.get("XDG_STATE_HOME") or state)
        ):
            raise ValueError("Installed watcher identity or state directory changed.")
        execution = None
        if self.config is not None and not worker.is_absolute():
            execution = _project_job(launch, raw, job, self.config)
        else:
            if not worker.is_absolute() or worker.resolve(strict=True) != folder / self.worker:
                raise ValueError("Installed watcher changed.")
            _owned(worker)
        _owned(base)
        _owned(checkpoint, private=True)
        active, _ = guidance._json(checkpoint, limit=4 * 1024 * 1024)
        owner = direct._mapping(active.get("owner"))
        guidance._text(owner.get("session_id"))
        frame, digest = guidance._json(base)
        if (
            active.get("status") != "active"
            or owner.get("native_id") != coordinator
            or frame.get("status") != "active"
            or direct._mapping(frame.get("holders")).get(self.holder) != coordinator
        ):
            raise ValueError("Missing active watcher owner or standing delegation.")
        return Standing(folder, digest, guidance._hash(owner), execution)


def pending(project: str) -> bool:
    """Inspect only the private local ledger. Idle ticks create no database."""
    guidance._sha(project)
    root = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    if not root.is_absolute() or (root / "kontor").is_symlink():
        raise ValueError("Invalid watcher state directory.")
    ledger = root / "kontor" / "guidance" / (project + ".sqlite3")
    try:
        folder = ledger.parent.lstat()
        if (
            not stat.S_ISDIR(folder.st_mode)
            or folder.st_uid != os.getuid()
            or folder.st_mode & 0o077
        ):
            raise ValueError("Unsafe watcher ledger directory.")
        _owned(ledger, private=True)
    except FileNotFoundError:
        return False
    try:
        with closing(sqlite3.connect(ledger.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
            from . import handoff
            return bool(next(handoff.pending(db), None) or (
                handoff._table(db, "supervised") and db.execute("SELECT 1 FROM supervised LIMIT 1").fetchone()
            ))
    except sqlite3.Error:
        raise ValueError("Unreadable watcher ledger.") from None


def check_handoff(pin: Path, host: Path, route: dict) -> None:
    """Verify the pinned proposal immediately before an effect. Never refresh it."""
    try:
        _, _, fleet, host_data = direct._sources(pin, host)
        binding = route.get("binding_key")
        if isinstance(binding, str) and binding.startswith("leadership/"):
            direct._leadership_root(pin, binding, hashlib.sha256(fleet).hexdigest())
        if isinstance(binding, str) and binding.startswith("team/") and guidance._delivery_configured(pin):
            direct.check_team_activation(pin, _settings(pin))
        window = route["receipt"]["body"]["selected_validity"]
        start, end = (
            datetime.strptime(window[key], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
            for key in ("observed_at", "valid_until")
        )
    except (KeyError, TypeError, ValueError, direct.yaml.YAMLError) as exc:
        raise ValueError("Invalid direct handoff.") from exc
    if (
        hashlib.sha256(fleet).hexdigest() != route.get("policy_hash")
        or hashlib.sha256(host_data).hexdigest() != route.get("host_hash")
        or end - start != timedelta(seconds=direct.MAX_AGE)
        or not start <= datetime.now(timezone.utc) < end
    ):
        raise ValueError("Direct proposal changed or expired.")


def _settings(pin: Path) -> dict:
    try:
        return direct._delivery(pin)
    except direct.yaml.YAMLError:
        raise ValueError("Invalid direct delivery policy.") from None


def _eligible(
    pin: Path, binding: str, *, live: bool = True
) -> tuple[str, frozenset[str], frozenset[tuple[str, str]]]:
    """Only the selected snapshot can match the live activation, never an earlier one."""
    settings = _settings(pin)
    role = guidance._text(direct._mapping(settings.get("roles")).get(binding))
    policy = dispatch._policy(pin, binding, role, live=live)
    if binding not in policy.get("watch_bindings", []):
        raise ValueError("Binding is not enabled for supervision.")
    permissions = frozenset(
        name
        for name in ("native_switch_bindings", "zerosub_exhaustion_bindings")
        if binding in policy.get(name, [])
    )
    modes = frozenset(
        (guidance._text(provider), guidance._text(mode))
        for provider, mode in policy["modes"].items()
    )
    if not modes:
        raise ValueError("No permitted provider modes.")
    return role, permissions, modes


@dataclass(frozen=True)
class Watcher:
    """Supervise only prospective registrations under one existing delegation."""

    tracker: tracking.Tracker | Project
    standing: Callable[[], Standing]
    schema: str = _SCHEMA
    review_target: Callable | None = None

    def _standing(self) -> Standing:
        proof = self.standing()
        info = proof.folder.lstat()
        if (
            not proof.folder.is_absolute()
            or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o022
        ):
            raise ValueError("Unsafe watcher directory.")
        if proof.job:
            expected = Project(proof.job.config, create_state=False)
            if expected.selector != self.tracker.selector:
                raise ValueError(_sentence(GRANT_FOLDER))
            if self.schema != _SCHEMA:
                raise ValueError(_sentence(GRANT_FORMAT))
        guidance._sha(proof.digest)
        guidance._sha(proof.owner)
        return proof

    def _selected(self) -> Path:
        if isinstance(self.tracker, Project):
            return self.tracker.selected()
        if not self.tracker.selector.is_absolute():
            raise ValueError("Expected an absolute watcher selector.")
        _owned(self.tracker.selector, private=True)
        return Path(self.tracker.selector.read_text().strip())

    def _git_origin(self, pin: Path, *, retained: bool) -> str:
        """Verify original Git content without fetching or restoring missing files."""
        if not isinstance(self.tracker, tracking.Tracker):
            raise ValueError("Expected a tracked project.")
        root = self.tracker._root()
        self.tracker._check_root(root)
        selected = self._selected()
        profile = self.tracker.bound_profile(root)
        repo = Path(profile["repo"])
        if (
            profile.get("branch") != self.tracker.branch
            or profile.get("config_path", "config") != self.tracker.config_path
            or not repo.is_absolute()
            or repo.resolve(strict=True) != repo
            or tracking._origin(repo) != profile["origin"]
            or not _same_folder(selected.parent, root)
            or not _same_folder(pin.parent, root)
            or not re.fullmatch("[0-9a-f]{40}(?:[0-9a-f]{24})?", pin.name)
            or (not retained and not _same_folder(pin, selected))
            or selected.name != self.tracker.tree(repo, profile["revision"])
        ):
            raise ValueError("Watcher requires the published project selection.")
        self.tracker.verify_snapshot(pin, tracking._blobs(repo, pin.name), profile["project"])
        return profile["origin"]

    def _source(self, pin: Path, *, retained: bool = False) -> dict:
        if isinstance(self.tracker, Project):
            _owned(self.tracker.record, private=True)
            origin = self.tracker.local_watch_origin(pin, retained=retained)
        else:
            origin = self._git_origin(pin, retained=retained)
        native = _settings(pin).get("paseo_project")
        if native is not None:
            native = direct._mapping(native)
            if set(native) != {"name", "id"}:
                raise ValueError("Invalid native project binding.")
            guidance._text(native["id"])
            guidance._text(native["name"])
        return {
            "native_project": guidance._hash(native) if native is not None else None,
            "selector": str(self.tracker.selector),
            "origin": origin,
            "project": guidance._config(pin)[0],
        }

    def authorize(self, pin: Path, digest: str, bindings: tuple[str, ...]) -> dict:
        """Create once while drained. Never rewrite an active or historical grant."""
        proof = self._standing()
        stop = proof.folder / "DISABLED"
        if (
            digest != proof.digest
            or not stop.is_file()
            or not bindings
            or len(set(bindings)) != len(bindings)
            or os.environ.get("PASEO_AGENT_ID")
        ):
            raise ValueError("Expected a stopped watcher, exact standing digest and bindings.")
        if self.schema == _JOB_SCHEMA or (self.schema == _SCHEMA and not proof.job):
            raise ValueError("New standalone grants require a project worker.")
        for binding in bindings:
            _eligible(pin, binding)
        source = self._source(pin)
        if isinstance(self.tracker, Project):
            self.tracker.check_admission(pin)
            source["local_snapshot"] = pin.name
        else:
            source.update(branch=self.tracker.branch, config_path=self.tracker.config_path)
        grant = dict(
            source,
            schema=guidance._text(self.schema),
            status="active",
            standing_sha256=proof.digest,
            owner=proof.owner,
            bindings=sorted(bindings),
            generation=os.urandom(16).hex(),
        )
        if proof.job:
            grant.update(schema=_JOB_SCHEMA, job=proof.job.digest)
        data = (json.dumps(grant, indent=2, sort_keys=True) + "\n").encode()
        amendment = proof.folder / _AMENDMENT
        _owned(stop)
        if (
            self._standing() != proof
            or not _same_folder(self._selected(), pin)
            or any(grant[k] != v for k, v in self._source(pin).items())
        ):
            raise ValueError("Watcher authority changed before enrollment.")
        fd = os.open(amendment, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "wb") as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
        return {"amendment": str(amendment), "digest": hashlib.sha256(data).hexdigest()}

    def unwatched_reason(self, pin: Path, binding: str, host: Path | None = None) -> str:
        """Fixed reason this watcher cannot watch the assignment, without host values."""
        try:
            proof = self._standing()
        except FileNotFoundError:
            return NO_GRANT
        except (OSError, ValueError) as error:
            text = str(error)
            if text == _sentence(GRANT_FORMAT):
                return GRANT_FORMAT
            if text == _sentence(GRANT_FOLDER) or "tick command" in text:
                return GRANT_FOLDER
            return WATCH_UNUSABLE
        except Exception:
            return WATCH_UNUSABLE
        amendment = proof.folder / _AMENDMENT
        try:
            _owned(amendment, private=True)
            grant, _ = guidance._json(amendment)
        except FileNotFoundError:
            return NO_GRANT
        except Exception:
            return WATCH_UNUSABLE
        expected_schema = _JOB_SCHEMA if proof.job else self.schema
        if grant.get("schema") != expected_schema:
            return GRANT_FORMAT
        if grant.get("selector") != str(self.tracker.selector):
            return GRANT_FOLDER
        try:
            watched = _settings(pin).get("watch_bindings", [])
        except Exception:
            return WATCH_UNUSABLE
        if not isinstance(watched, list) or any(
            not isinstance(name, str) for name in watched
        ):
            return WATCH_UNUSABLE
        if binding not in watched:
            return ROLE_NOT_WATCHED
        if not isinstance(grant.get("bindings"), list) or binding not in grant["bindings"]:
            return GRANT_BINDING
        try:
            source = self._source(pin, retained=False)
        except Exception:
            return WATCH_UNUSABLE
        if any(grant.get(k) != v for k, v in source.items()):
            return GRANT_FOLDER
        try:
            self.read_grant(enrolling=True, host=host)
        except ValueError as error:
            text = str(error)
            if text == _sentence(GRANT_FORMAT):
                return GRANT_FORMAT
            if text == _sentence(GRANT_FOLDER):
                return GRANT_FOLDER
            return WATCH_UNUSABLE
        except Exception:
            return WATCH_UNUSABLE
        return WATCH_UNUSABLE

    def read_grant(
        self, *, executing: bool = False, enrolling: bool = False, host: Path | None = None
    ) -> tuple[dict, str]:
        proof = self._standing()
        amendment = proof.folder / _AMENDMENT
        _owned(amendment, private=True)
        grant, token = guidance._json(amendment)
        if proof.job:
            if grant.get("job") != proof.job.digest:
                raise ValueError("Project worker changed.")
            if host is not None:
                _check_resolver(host, proof.job.resolver)
        elif self.schema == _JOB_SCHEMA or "job" in grant:
            raise ValueError("Missing project worker.")
        if isinstance(self.tracker, Project):
            self.tracker.check_watch_state()
            guidance._sha(grant.get("local_snapshot"))
            if "branch" in grant or "config_path" in grant:
                raise ValueError("Expected a local delegation.")
        else:
            # Only the explicitly selected legacy project adapter predates these fields.
            legacy = self.schema != _SCHEMA and "branch" not in grant and "config_path" not in grant
            if "local_snapshot" in grant or (
                not legacy
                and (grant.get("branch"), grant.get("config_path"))
                != (self.tracker.branch, self.tracker.config_path)
            ):
                raise ValueError("Expected a tracked delegation.")
        if grant.get("schema") != (_JOB_SCHEMA if proof.job else self.schema):
            raise ValueError(_sentence(GRANT_FORMAT))
        if grant.get("selector") != str(self.tracker.selector):
            raise ValueError(_sentence(GRANT_FOLDER))
        if (
            os.path.lexists(proof.folder / "DISABLED")
            or grant.get("standing_sha256") != proof.digest
            or grant.get("status") != "active"
            or grant.get("owner") != proof.owner
            or not isinstance(grant.get("generation"), str)
            or not re.fullmatch("[0-9a-f]{32}", grant["generation"])
            or not isinstance(grant.get("bindings"), list)
            or not all(isinstance(key, str) and key for key in grant["bindings"])
            or grant["bindings"] != sorted(set(grant["bindings"]))
            or not grant["bindings"]
        ):
            raise ValueError("Watcher authorization stopped or changed.")
        guidance._sha(grant.get("project"))
        guidance._sha(grant.get("origin"))
        if proof.job and (executing or enrolling):
            proof.job.check_loaded(executing=executing)
        return grant, token

    def registration(
        self, pin: Path, binding: str, host: Path | None = None, *, retained: bool = False
    ) -> str | None:
        """Enroll only at first dispatch. Retained pins honor subsequent revocation."""
        try:
            grant, token = self.read_grant(enrolling=not retained, host=host)
            if binding not in grant["bindings"]:
                return None
            source = self._source(pin, retained=retained)
            if any(grant.get(k) != v for k, v in source.items()):
                return None
            current = self._selected()
            role, permissions, modes = _eligible(
                pin, binding, live=_same_folder(pin, current)
            )
            if isinstance(self.tracker, Project):
                if not retained:
                    self.tracker.check_admission(pin)
                approved = self.tracker.retained(grant["local_snapshot"])
                if not _same_folder(approved, pin):
                    original_role, allowed, providers = _eligible(approved, binding, live=False)
                    if role != original_role or not permissions <= allowed or not modes <= providers:
                        return None
            if not _same_folder(current, pin):
                if not retained or self._source(current) != source:
                    return None
                current_role, current_permissions, current_modes = _eligible(current, binding)
                if (
                    role != current_role
                    or not permissions <= current_permissions
                    or not modes <= current_modes
                ):
                    return None
            if isinstance(self.tracker, Project) and self._source(pin, retained=retained) != source:
                return None
            if (
                self.read_grant(host=host)[1] == token
                and _same_folder(self._selected(), current)
            ):
                return token
            return None
        except (OSError, ValueError, RuntimeError, TypeError, AttributeError, KeyError):
            return None

    def recover(self, pin: Path, digest: str) -> list[dict]:
        """Bind a sweep to the selected project and recheck authority before each effect."""

        def authorized() -> dict:
            grant, token = self.read_grant(executing=True)
            if token != digest or not _same_folder(self._selected(), pin):
                raise ValueError("Watcher delegation or selection changed.")
            return grant

        try:
            grant = authorized()
        except FileNotFoundError:
            raise ValueError(_sentence(NO_GRANT)) from None
        if any(grant.get(k) != v for k, v in self._source(pin).items()):
            raise ValueError(_sentence(GRANT_FOLDER))

        def active_digest() -> str:
            authorized()
            return digest

        return supervision.sweep(
            pin,
            check_handoff,
            active_digest,
            watch_grant=partial(self.registration, retained=True),
            enroll=self.registration,
            review_target=self.review_target,
        )

    def tick(self, *, dry_run: bool = False) -> list[dict]:
        """Run once from the existing scheduler. Idle means no Git or provider calls."""
        if dry_run:
            return []
        folder = self._standing().folder
        if os.path.lexists(folder / "DISABLED") or not os.path.lexists(folder / _AMENDMENT):
            return []
        grant, digest = self.read_grant()
        if not pending(grant["project"]):
            return []
        return self.recover(self._selected(), digest)

"""Apply one edited private fleet: check it, show it, activate it, or put it back.

The person edits the project's own configuration folder. This module compares it
with the fleet that the local Kontor service runs, asks for one decision, and
moves the service to exactly the shown files. A failure restores the previous
service and folder, and keeps the edits aside. It never changes a watch permission.
"""

from __future__ import annotations

import contextlib
import hashlib
import json
import os
import re
import signal
import sqlite3
import subprocess
import tempfile
import time
from collections.abc import Callable
from contextlib import closing
from dataclasses import dataclass
from pathlib import Path

from . import direct, guidance, replica, tracking, watcher
from .project import (
    Project,
    _digest,
    _read_local,
    _regular,
    _same_folder,
    _yaml,
    enrolled,
    physical_folder,
    registered_local_folder,
)

_FLEET = Path("orchestration/fleet.yml")
_ENTRY = Path("orchestration/orchestration.yml")
_HOST = Path("host.yml")
# The service folder keeps its own copy of these files. Every other source is
# pinned by the active bundle, so an edit there needs its own release. The two
# desk files are optional, read again every round, and need no restart.
_DESK = (Path("orchestration/review-desk.yml"), Path("packs/advisors.yml"))
_FILES = (
    _FLEET,
    Path("orchestration/fleet-metadata.yml"),
    _HOST,
    _ENTRY,
    *_DESK,
)
# Kontor's own immutable copy of the orchestration source, addressed by hash.
_SOURCE_HISTORY = Path("orchestration-history/sources")
# A busy computer needs minutes for its own checks before the service answers.
_WAIT = 300.0
_GONE = 15.0


class ApplyError(ValueError):
    """A reason that is safe to show, with nothing left half changed."""


def _require(valid: object, reason: str) -> None:
    if not valid:
        raise ApplyError(reason)


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _service_folder(folder: Path) -> Path:
    """Resolve machine aliases in the parent, keeping the named folder a real leaf."""
    if not folder.is_absolute():
        raise ApplyError(
            "The service --config-dir launch setting must name an absolute directory path without links."
        )
    if folder.name in ("", ".", ".."):
        raise ApplyError(
            "The service --config-dir launch setting must name an existing absolute directory without links."
        )
    try:
        parent = folder.parent.resolve(strict=True)
    except FileNotFoundError:
        raise ApplyError(
            "The service --config-dir launch setting is stale: it names a folder that does not exist and must name an existing absolute directory without links."
        ) from None
    except (OSError, ValueError, RuntimeError):
        raise ApplyError(
            "The service --config-dir launch setting must name an existing absolute directory without links."
        ) from None
    try:
        return physical_folder(parent / folder.name)
    except FileNotFoundError:
        raise ApplyError(
            "The service --config-dir launch setting is stale: it names a folder that does not exist and must name an existing absolute directory without links."
        ) from None
    except (OSError, ValueError, RuntimeError, ApplyError):
        raise ApplyError(
            "The service --config-dir launch setting must name an existing absolute directory without links."
        ) from None


def _job_environment(report: str, name: str) -> str | None:
    """Read one launchd job environment setting, refusing conflicting copies."""
    sections = re.findall(
        r"^\tenvironment = \{\n(.*?)^\t\}$", report, re.M | re.S
    )
    if not sections:
        return None
    values: list[str] = []
    for section in sections:
        for line in section.splitlines():
            match = re.match(r"^\t\t" + re.escape(name) + r" => (.*)$", line)
            if match:
                values.append(match.group(1).strip().strip('"'))
    unique = list(dict.fromkeys(values))
    if len(unique) > 1:
        raise ApplyError(
            f"The service launch setting has conflicting {name} entries; keep one."
        )
    if not unique or not unique[0].strip():
        return None
    return unique[0].strip()


@dataclass(frozen=True)
class Service:
    """The running local Kontor job, read from launchd and never from a guess."""

    target: str
    kontor: Path
    state: Path
    folder: Path
    url: str
    # True when the job reads the registered project folder itself; legacy
    # jobs keep a separate service copy and allow only that own-copy mode.
    registered: bool = False

    @classmethod
    def read(cls, label: str) -> Service:
        _require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", label), "Invalid service label.")
        target = f"gui/{os.getuid()}/{label}"
        report = watcher._job_report(target)
        found = re.findall(
            r"^\targuments = \{\n(.*?)^\t\}$", report, re.M | re.S
        )
        _require(len(found) == 1, "Cannot read the running Kontor service.")
        args = [line[2:] for line in found[0].splitlines()]

        def all_options(name: str) -> list[str]:
            values = []
            for index, argument in enumerate(args):
                if argument == name:
                    if index + 1 >= len(args):
                        raise ApplyError(f"The service {name} launch setting has no value.")
                    values.append(args[index + 1])
                elif argument.startswith(name + "="):
                    values.append(argument.split("=", 1)[1])
            return values

        def option(name: str) -> str:
            values = all_options(name)
            _require(len(values) == 1, f"The service has no {name}.")
            return values[0]

        def single(name: str, *, required: bool = False) -> str | None:
            values = all_options(name)
            if len(values) > 1:
                raise ApplyError(
                    f"The service launch setting has conflicting {name} entries; keep one."
                )
            if not values:
                if required:
                    raise ApplyError(f"The service has no {name}.")
                return None
            value = values[0].strip()
            if not value:
                raise ApplyError(f"The service {name} launch setting has no value.")
            return value

        daemon = [Path(arg) for arg in args if Path(arg).name == "kontor-daemon"]
        _require(len(daemon) == 1, "This job does not run the Kontor service.")
        configured = single("--config-dir")
        explicit_environment = _job_environment(report, "KONTOR_CONFIG_DIR")
        if configured is not None:
            selected = configured
        elif explicit_environment is not None:
            selected = explicit_environment
        else:
            try:
                registered = _service_folder(enrolled())
            except ApplyError as error:
                raise ApplyError(
                    "The service has no --config-dir launch setting and no usable registered "
                    f"project folder: {error}"
                ) from None
            except (ValueError, OSError, RuntimeError) as error:
                raise ApplyError(
                    "The service has no --config-dir launch setting and no usable registered "
                    f"project folder: {_reason(error)}"
                ) from None
            return cls(
                target,
                daemon[0].with_name("kontor"),
                Path(option("--state-root")).resolve(strict=True),
                registered,
                f"http://127.0.0.1:{int(option('--port'))}",
                True,
            )
        folder = _service_folder(Path(selected))
        # The registered folder itself is the single-source mode. A launch
        # setting naming another existing folder remains the legacy own-copy
        # mode, whose own-copy guard stays in apply/edit.
        registered = registered_local_folder(folder) is not None
        return cls(
            target,
            daemon[0].with_name("kontor"),
            Path(option("--state-root")).resolve(strict=True),
            folder,
            f"http://127.0.0.1:{int(option('--port'))}",
            registered,
        )

    def process(self) -> str | None:
        """Ask launchd again when a busy computer answers too late."""
        for left in range(4, -1, -1):
            try:
                found = re.findall(r"^\tpid = (\d+)$", watcher._job_report(self.target), re.M)
                return found[0] if found else None
            except ValueError:
                _require(left, "launchd does not answer about the Kontor service.")
                time.sleep(1)

    def realm(self) -> str:
        """The reply names the realm. Every later call must name the same one."""
        try:
            reply = subprocess.run(
                [str(self.kontor), "--state-root", str(self.state), "--base-url", self.url,
                 "realm-get"],
                capture_output=True, timeout=15, check=False,
                env={"HOME": str(Path.home()), "PATH": os.defpath},
            )
            return guidance._text(direct._mapping(json.loads(reply.stdout)["body"])["realm_id"])
        except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
            raise ApplyError("The Kontor service does not answer.") from None

    def loaded(self, host: Path) -> bool:
        """The service reads its accounts only when it starts.

        A copy can keep an old modification time, but never an old change time.
        """
        return host.stat().st_ctime <= (self.state / "endpoint.json").stat().st_mtime

    def restart(self, realm: str) -> None:
        """Stop gracefully, start again and wait for the same realm."""
        old = self.process()
        if old:
            _launchctl("kill", "SIGINT", self.target)
            _until(lambda: self.process() != old, "The Kontor service did not stop.")
        if not self.process():
            _launchctl("kickstart", self.target)

        seen, alive = set(), time.monotonic()

        def ready() -> bool:
            nonlocal alive
            pid = self.process()
            if pid:
                seen.add(pid)
                alive = time.monotonic()
            # launchd starts a service that failed again, as another process.
            _require(len(seen) < 2 and time.monotonic() - alive < _GONE,
                     "The Kontor service stopped during its start.")
            try:
                return self.realm() == realm
            except ApplyError:
                return False

        _until(ready, "The Kontor service did not answer after its start.")


def _launchctl(*args: str) -> None:
    try:
        subprocess.run(["/bin/launchctl", *args], capture_output=True, timeout=30, check=True)
    except (OSError, subprocess.SubprocessError):
        raise ApplyError(f"launchctl {args[0]} failed.") from None


def _until(done: Callable[[], bool], reason: str) -> None:
    end = time.monotonic() + _WAIT
    while not done():
        _require(time.monotonic() < end, reason)
        time.sleep(0.5)


@contextlib.contextmanager
def _ignore_stops():
    """Ignore SIGINT and SIGTERM while a recovery must finish, then restore them."""
    numbers = [getattr(signal, name) for name in ("SIGINT", "SIGTERM") if hasattr(signal, name)]
    previous = []
    try:
        previous = [(number, signal.getsignal(number)) for number in numbers]
        for number in numbers:
            signal.signal(number, signal.SIG_IGN)
    except (ValueError, OSError):
        # Outside the main thread Python cannot set handlers; run as today.
        for number, handler in reversed(previous):
            try:
                signal.signal(number, handler)
            except (ValueError, OSError):
                pass
        yield
        return
    try:
        yield
    finally:
        for number, handler in reversed(previous):
            signal.signal(number, handler)


@contextlib.contextmanager
def stops_undo():
    """Turn the first SIGINT or SIGTERM into a stop, then ignore later stops.

    The first signal starts the way back while later signals are ignored until
    this context ends, and the earlier handlers are restored after it.
    """
    numbers = [getattr(signal, name) for name in ("SIGINT", "SIGTERM") if hasattr(signal, name)]
    if not numbers:
        yield
        return
    try:
        previous = [(number, signal.getsignal(number)) for number in numbers]
    except (ValueError, OSError):
        yield
        return
    stack = contextlib.ExitStack()
    stopped = False

    def stop(_signum, _frame):
        nonlocal stopped
        if stopped:
            return
        stopped = True
        stack.enter_context(_ignore_stops())
        raise KeyboardInterrupt()

    try:
        for number, _ in previous:
            signal.signal(number, stop)
    except (ValueError, OSError):
        for number, handler in previous:
            try:
                signal.signal(number, handler)
            except (ValueError, OSError):
                pass
        yield
        return
    try:
        yield
    finally:
        stack.close()
        for number, handler in previous:
            signal.signal(number, handler)


class _PutChanged(ApplyError):
    """The target no longer holds the content the caller last compared."""


_MISSING = object()


def _put(path: Path, data: bytes, expected: bytes | None | object = _MISSING) -> None:
    """Replace one file completely, so a reader never sees a part of it."""
    with tempfile.TemporaryDirectory(dir=path.parent) as staging:
        draft = Path(staging) / path.name
        with draft.open("wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        draft.chmod(path.stat().st_mode & 0o777 if path.exists() else 0o600)
        if expected is not _MISSING:
            try:
                current = _regular(path)
            except FileNotFoundError:
                current = None
            except (OSError, ValueError):
                raise _PutChanged("The file changed while it was being saved.") from None
            if current != expected:
                raise _PutChanged("The file changed while it was being saved.")
        # The rest of a microsecond between that read and the rename stays.
        os.replace(draft, path)


def _chains(policy: dict) -> dict[str, tuple[list[str], dict[str, list]]]:
    """Give each role its steps and their settings, so a changed account also counts."""
    models, domains = direct._mapping(policy["models"]), direct._mapping(policy["domains"])
    chains, result = direct._mapping(policy["chains"]), {}
    for binding, chain in direct._mapping(policy["bindings"]).items():
        steps, settings = [], {}
        for group in chains[chain]:
            names = [group] if isinstance(group, str) else list(group)
            steps.append(" or ".join(names))
            for name in names:
                model = direct._mapping(models[name.split("@")[0]])
                settings[name] = [model, domains[model["domain"]]]
        result[binding] = (steps, settings)
    return result


def _settings(old: dict[str, list], new: dict[str, list]) -> list[str]:
    """Name the steps that keep their name but not their model or account."""
    return [
        f"{name}: {old[name][0].get('id')} becomes {new[name][0].get('id')}"
        if old[name][0].get("id") != new[name][0].get("id") else f"{name}: other settings"
        for name in sorted(old.keys() & new.keys()) if old[name] != new[name]
    ]


def _cli_only(path: tuple[object, ...]) -> bool:
    return (
        (len(path) >= 2 and path[:2] == ("project", "cli"))
        or path == ("project", "repository_catalog")
    )


def _flatten(
    value: object, path: tuple[object, ...] = ()
) -> dict[tuple[object, ...], object]:
    if isinstance(value, dict):
        if not value and path:
            empty: dict[str, object] = {}
            return {path: empty}
        result: dict[tuple[object, ...], object] = {}
        for key, item in value.items():
            result.update(_flatten(item, (*path, key)))
        return result
    return {path: value} if path else {}


def _show(value: object) -> str:
    try:
        return json.dumps(value, sort_keys=True, ensure_ascii=False, default=str)
    except (TypeError, ValueError, RecursionError, OverflowError):
        try:
            return repr(value)
        except (TypeError, ValueError, RecursionError, OverflowError):
            return "<value>"


def _key_name(path: tuple[object, ...]) -> str:
    """Join a real key path for display; quote keys that need it."""
    parts = []
    for key in path:
        if isinstance(key, str) and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_-]*", key):
            parts.append(key)
        else:
            parts.append(json.dumps(key, ensure_ascii=False, default=str))
    return ".".join(parts)


def _key_order(path: tuple[object, ...]) -> tuple[tuple[str, str], ...]:
    return tuple((type(key).__name__, repr(key)) for key in path)


def _same(left: object, right: object) -> bool:
    """Compare parsed settings strictly, including value types at any depth."""
    if type(left) is not type(right):
        return False
    if isinstance(left, dict):
        if len(left) != len(right):
            return False
        remaining = list(right.items())
        for key, value in left.items():
            for index, (other, other_value) in enumerate(remaining):
                if (type(key) is type(other) and key == other
                        and _same(value, other_value)):
                    remaining.pop(index)
                    break
            else:
                return False
        return True
    if isinstance(left, list):
        return len(left) == len(right) and all(
            _same(item, other) for item, other in zip(left, right)
        )
    return left == right


def _changed_settings(
    old: bytes, new: bytes, name: Path = _ENTRY
) -> tuple[list[str], list[str], bool]:
    """Show changed settings by key; report comments or layout only separately."""
    if old == new:
        return [], [], False
    shown = str(name)
    try:
        after_document = _yaml(new)
    except (ValueError, TypeError):
        raise ApplyError(
            f"{shown} is not valid YAML; nothing was changed."
        ) from None
    try:
        before_document = _yaml(old)
    except (ValueError, TypeError):
        return [
            f"The old {shown} cannot be read, so the "
            "individual settings cannot be compared."
        ], [(shown,)], False
    general = (
        f"{shown} changed in a way that cannot be "
        "shown setting by setting."
    )
    try:
        if _same(before_document, after_document):
            return [f"Only comments or layout changed in {shown}."], [], True
        before, after = _flatten(before_document), _flatten(after_document)
        lines, keys = [], []
        for path in sorted(before.keys() | after.keys(), key=_key_order):
            name = _key_name(path)
            if path not in before:
                lines.append(f"{name}: added, not set becomes {_show(after[path])}")
                keys.append(path)
            elif path not in after:
                lines.append(f"{name}: removed, {_show(before[path])} becomes not set")
                keys.append(path)
            elif not _same(before[path], after[path]):
                lines.append(f"{name}: changed, {_show(before[path])} becomes {_show(after[path])}")
                keys.append(path)
        if not lines:
            return [general], [(shown,)], False
        return lines, keys, False
    except (TypeError, ValueError, RecursionError, OverflowError, KeyError):
        return [general], [(shown,)], False


def _role_lines(old: object, new: object) -> list[str]:
    """Show role-file keys by name only, never their long text."""
    before = _flatten(old) if isinstance(old, dict) else {}
    after = _flatten(new) if isinstance(new, dict) else {}
    lines = []
    for path in sorted(before.keys() | after.keys(), key=_key_order):
        key = _key_name(path) or "<root>"
        if path not in before:
            lines.append(f"{key}: added")
        elif path not in after:
            lines.append(f"{key}: removed")
        elif not _same(before[path], after[path]):
            lines.append(f"{key}: changed")
    return lines


def _desk_changes(
    old: bytes | None, new: bytes | None, name: Path
) -> list[str]:
    """Show changed optional desk files; a role file stays key by key."""
    if old == new:
        return []
    role_file = name == _DESK[1]
    if old is None or new is None:
        if new is not None:
            try:
                after = _yaml(new)
            except (ValueError, TypeError):
                raise ApplyError(
                    f"{name} is not valid YAML; nothing was changed."
                ) from None
            if role_file:
                return [f"{name}: added."] + _role_lines({}, after)
            lines, _, _ = _changed_settings(b"{}\n", new, name)
            return [f"{name}: added."] + lines
        return [f"{name}: removed."]
    if role_file:
        try:
            before, after = _yaml(old), _yaml(new)
        except (ValueError, TypeError):
            try:
                _yaml(new)
            except (ValueError, TypeError):
                raise ApplyError(
                    f"{name} is not valid YAML; nothing was changed."
                ) from None
            return [
                f"{name}: changed, the old {name} cannot be read, so the role "
                "changes cannot be shown."
            ]
        if _same(before, after):
            return [f"{name}: only comments or layout changed."]
        return [f"{name}: changed."] + _role_lines(before, after)
    lines, _, layout = _changed_settings(old, new, name)
    if layout:
        return [f"{name}: only comments or layout changed."]
    if len(lines) == 1:
        unreadable = (
            f"The old {name} cannot be read, so the individual settings "
            "cannot be compared."
        )
        if lines[0] == unreadable:
            return [
                f"{name}: changed, the old {name} cannot be read, so the "
                "individual settings cannot be compared."
            ]
        general = (
            f"{name} changed in a way that cannot be "
            "shown setting by setting."
        )
        if lines[0] == general:
            return [
                f"{name}: changed in a way that cannot be shown setting by setting."
            ]
    return [f"{name}: changed."] + lines


def _open_jobs(project: str) -> list[dict]:
    if not watcher.pending(project):
        return []
    ledger = guidance._state_file(project, create=False)
    with closing(sqlite3.connect(ledger.as_uri() + "?mode=ro", uri=True, timeout=5)) as db:
        from . import handoff

        # A refusal can wake the watcher before the first supervised order.
        if not handoff._table(db, "supervised"):
            return []
        return [json.loads(row[0]) for row in db.execute("SELECT request FROM supervised")]


@dataclass(frozen=True)
class Plan:
    """The exact files that were checked and what they change."""

    project: Project
    service: Service
    realm: str
    files: dict[Path, bytes]
    copies: dict[Path, bytes]
    active: bytes
    entry: bytes
    bundle: str
    folder: dict[Path, bytes]
    roles: dict[str, dict]
    changes: list[str]
    desk: bool
    restart: bool
    accounts_restart: bool
    settings_restart: bool
    activate: bool

    @property
    def snapshot(self) -> str:
        """The selection that this folder becomes, with every other setting in it."""
        return _digest(self.folder)

    @property
    def approval(self) -> str:
        """One digest names every shown file, the fleet it replaces and the effects."""
        return guidance._hash([
            self.bundle, self.snapshot, self.activate, self.restart, _sha(self.entry),
            *({str(k): _sha(v) for k, v in files.items()} for files in (self.files, self.copies)),
        ])

    def current(self) -> bool:
        """Is the edited folder, with every other setting, still the checked one?"""
        return (_load(self.project.config) == self.files
                and _read_local(self.project.config, None) == self.folder)

    @property
    def nothing(self) -> bool:
        return not self.activate and not self.restart and self.files == self.copies

    def lines(self) -> list[str]:
        """Plain text for the person who decides."""
        if self.nothing:
            return ["Kontor already runs this fleet. There is nothing to apply."]
        text = []
        for role, change in sorted(self.roles.items()):
            text += [role, f"  before: {change['before']}", f"  after:  {change['after']}"]
            text += [f"  changed: {line}" for line in change["settings"]]
            if change["now"]:
                text.append(f"  first usable now: {change['now']}")
        if not self.roles:
            text.append("No role gets another model.")
        text += self.changes
        if self.desk:
            text.append(
                "The review desk reads orchestration/review-desk.yml and "
                "packs/advisors.yml within a minute; it starts no review when it "
                "cannot use them, and the reason is in the daemon log."
            )
        if self.restart:
            if self.accounts_restart and self.settings_restart:
                text.append("The accounts and project settings changed, so the Kontor "
                            "service restarts once. That can take a few minutes.")
            elif self.accounts_restart:
                text.append("The accounts changed, so the Kontor service restarts once. "
                            "That can take a few minutes.")
            else:
                text.append("The project settings changed, so the Kontor service "
                            "restarts once. That can take a few minutes.")
        return text


def _load(root: Path) -> dict[Path, bytes]:
    return {
        name: _regular(root / name)
        for name in _FILES
        if os.path.lexists(root / name)
    }


def _target(service: Service, realm: str) -> replica._Target:
    target = replica._Target(service.kontor.resolve(strict=True), service.state, realm, service.url)
    target.validate()
    return target


def _route(config: Path, binding: str) -> str:
    try:
        route = direct.resolve_direct(config, config / _HOST, binding)
    except direct.DirectRouteError as reason:
        raise ApplyError(f"{binding}: no usable model now. {reason}") from None
    return f"{route['model']} ({route['effort'] or 'default effort'})"


def _check_desk(service: Service, config: Path) -> list[str]:
    """Use the installed service parser before publishing any draft bytes."""
    try:
        result = subprocess.run(
            [str(service.kontor.with_name("kontor-daemon")), "--config-dir", str(config),
             "check-review-desk"],
            capture_output=True, timeout=30, check=False,
            env={"HOME": str(Path.home()), "PATH": os.defpath},
        )
        # On rejection the daemon prints the JSON diagnostic, then logs
        # its process exit on stdout. Keep successful responses strict.
        report = json.loads(result.stdout.partition(b"\n")[0] if result.returncode else result.stdout)
    except (OSError, ValueError, subprocess.SubprocessError):
        raise ApplyError("Cannot validate the review desk with the installed daemon.") from None
    if isinstance(report, dict) and isinstance(report.get("error"), str):
        raise ApplyError(f"Review desk: {report['error'][:500]}")
    warnings = report.get("warnings") if isinstance(report, dict) else None
    _require(result.returncode == 0 and isinstance(warnings, list)
             and all(isinstance(line, str) for line in warnings),
             "The installed daemon did not confirm the review desk settings.")
    return warnings


def prepare(config: Path) -> Plan:
    """Check the edited folder against the running service, without any change."""
    try:
        entry_data = _regular(config / _ENTRY)
    except (OSError, ValueError):
        entry_data = None
    if entry_data is not None:
        try:
            loaded = direct.load_settings(entry_data)
        except direct.yaml.YAMLError:
            raise ApplyError(
                "orchestration/orchestration.yml is not valid YAML; nothing was changed."
            ) from None
        except direct.DirectRouteError as reason:
            if str(reason) == "Duplicate configuration key.":
                raise ApplyError(
                    "orchestration/orchestration.yml has a duplicate key; "
                    "nothing was changed."
                ) from None
            raise
        if not isinstance(loaded, dict):
            raise ApplyError(
                "orchestration/orchestration.yml must be a mapping; nothing was changed."
            )
    project = Project(config, create_state=False)
    profile = project._profile()
    _require(
        profile["source"] == "local" and "shared_fleet" not in profile,
        "This project follows another fleet source. Change the fleet there.",
    )
    try:
        project.check_pending()
    except (ValueError, OSError) as reason:
        raise ApplyError(_reason(reason)) from None
    files, folder = _load(project.config), _read_local(project.config, None)
    _require(_FLEET in files and _HOST in files and _ENTRY in files,
             "The folder needs fleet.yml, orchestration.yml and host.yml.")
    host = _yaml(files[_HOST])
    labels = direct._mapping(direct._mapping(host.get("launchd")).get("labels"))
    service = Service.read(guidance._text(labels.get("daemon")))
    if service.registered:
        _require(
            _same_folder(service.folder, project.config),
            "The service reads another project's configuration folder.",
        )
    else:
        _require(
            not _same_folder(service.folder, project.config),
            "The service must keep its own copy of the fleet.",
        )
    copies = _load(service.folder)
    removed = [str(name) for name in _DESK if name in copies and name not in files]
    _require(
        not removed,
        f"{', '.join(removed)} {'is' if len(removed) == 1 else 'are'} in the service "
        f"folder but not in the edited folder. Refusing to remove "
        f"{'it' if len(removed) == 1 else 'them'}; nothing was changed. "
        "Use live or the STOP file to switch the desk off.",
    )
    required_files = {name for name in files if name not in _DESK}
    required_copies = {name for name in copies if name not in _DESK}
    _require(required_copies == required_files, "The service folder has another set of files.")
    realm = service.realm()
    try:
        target = _target(service, realm)
        _, active = target.current()
        sources = replica._sources(project.config)
        # An interrupted update can leave an old copy. Kontor's own history cannot.
        policy = replica._hash(active["policy_hash"])
        running = _regular(service.state / "fleet-history" / f"{policy}.yml")
        _require(_sha(running) == policy, "Kontor's record of the active fleet changed.")
        try:
            active_sources = direct._mapping(active.get("sources"))
            entry_hash = replica._hash(active_sources.get(replica.ENTRY_SOURCE))
            active_entry = _regular(service.state / _SOURCE_HISTORY / f"{entry_hash}.yml")
        except (OSError, ValueError, replica._Hold):
            raise ApplyError("Kontor's record of the active project settings changed.") from None
        _require(_sha(active_entry) == entry_hash,
                 "Kontor's record of the active project settings changed.")
        replica._check_sources(
            active, sources, include_fleet=False,
            approved_orchestration=_sha(files[_ENTRY]),
        )
        activate = _sha(files[_FLEET]) != policy or _sha(files[_ENTRY]) != entry_hash
        moved = files[_HOST] != copies[_HOST]
        changes, changed_keys, _ = _changed_settings(active_entry, files[_ENTRY])
        for name in _DESK:
            changes += _desk_changes(copies.get(name), files.get(name), name)
        if _DESK[0] in files and (activate or moved or any(
            files.get(name) != copies.get(name) for name in _DESK
        )):
            changes.extend(_check_desk(service, project.config))
        restart_keys = set(changed_keys)
        baselines = [active_entry, copies[_ENTRY]]
        try:
            baselines.append(_regular(project.selected() / _ENTRY))
        except (OSError, ValueError):
            pass
        for baseline in baselines:
            if baseline != files[_ENTRY]:
                restart_keys.update(_changed_settings(baseline, files[_ENTRY])[1])
        settings_restart = any(not _cli_only(key) for key in restart_keys)
        accounts_restart = moved or not service.loaded(service.folder / _HOST)
        restart = accounts_restart or settings_restart
        if activate or restart:
            target.require_idle()
        if activate:
            replica._preview(target, active, sources, [
                part for name, flag in replica._INPUTS.items()
                for part in (flag, sources[name].decode("utf-8"))
            ])
    except replica._Hold as reason:
        raise ApplyError(f"Kontor did not accept this change: {reason}.") from None
    if moved:
        # Work from an earlier version reads the service's file by its path.
        blocked = [
            job["goal_id"]
            for job in _open_jobs(project.identity)
            if any(
                _same_folder(Path(job["host"]), candidate)
                for candidate in (service.folder / _HOST, project.config / _HOST)
            )
        ]
        _require(not blocked, "Wait for these older jobs, they still read the accounts file: "
                 + ", ".join(sorted(blocked)))
    before, after = _chains(_yaml(running)), _chains(_yaml(files[_FLEET]))
    roles, checked = {}, {}
    for role in sorted(before.keys() | after.keys()):
        old, new = before.get(role, ([], {})), after.get(role, ([], {}))
        if old == new:
            continue
        now = None
        # A leadership or committee seat resolves only from an active fleet.
        if new[0] and direct._single(role) and not role.startswith("leadership/"):
            key = tuple(new[0])
            now = checked[key] = checked.get(key) or _route(project.config, role)
        roles[role] = dict(before=" > ".join(old[0]) or "none", after=" > ".join(new[0]) or "none",
                           settings=_settings(old[1], new[1]), now=now)
    desk = any(copies.get(name) != files.get(name) for name in _DESK)
    plan = Plan(project, service, realm, files, copies, running, active_entry,
                guidance._text(active["source_bundle_hash"]), folder, roles, changes,
                desk, restart, accounts_restart, settings_restart, activate)
    _require(plan.current(), "The files changed during the check. Run it again.")
    return plan


def _activate(plan: Plan, root: Path, policy: str, entry: str) -> None:
    result = replica.replicate(
        root, plan.service.state, plan.realm, policy,
        approved_orchestration_hash=entry, authorized=True,
        kontor=plan.service.kontor.resolve(strict=True),
        receipt_dir=plan.project.state / "receipts", base_url=plan.service.url,
    )
    _require(result["status"] in ("activated", "unchanged"),
             f"Kontor did not activate the fleet: {result.get('reason')}.")


def _copy(plan: Plan, files: dict[Path, bytes]) -> None:
    for name, data in files.items():
        path = plan.service.folder / name
        current = _regular(path) if path.exists() else None
        if current != data:
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            _put(path, data, expected=current)


def _undo(plan: Plan, *, restarted: bool, locked: bool = False) -> str:
    """Return the service, the folder and the selection to what they were before.

    New work follows the folder, so a failed edit must not stay there. Keep it
    aside for the person, and never replace a file that they changed again.
    """
    for name, data in plan.files.items():
        if name not in plan.copies:
            path = plan.service.folder / name
            if path.exists() and _regular(path) == data:
                path.unlink()
    before = {**plan.copies, _FLEET: plan.active, _ENTRY: plan.entry}
    _copy(plan, before)
    if restarted:
        plan.service.restart(plan.realm)
    _activate(plan, plan.service.folder, _sha(plan.active), _sha(plan.entry))
    aside = plan.project.state / "failed-edits" / plan.approval[:12]
    for name, data in plan.files.items():
        (aside / name).parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        (aside / name).write_bytes(data)
        (aside / name).chmod(0o600)
    later = []
    managed = set(before) | set(plan.files)
    for name in sorted(managed, key=str):
        old = before.get(name)
        applied = plan.files.get(name)
        path = plan.project.config / name
        now = _regular(path) if path.exists() else None
        if old is None:
            if now == applied:
                try:
                    path.unlink()
                except FileNotFoundError:
                    pass
            elif now is not None:
                later.append(str(name))
        elif now is None or now == applied:
            if now != old:
                try:
                    _put(path, old, expected=now)
                except _PutChanged:
                    later.append(str(name))
        elif now != old:
            later.append(str(name))
    broken = False
    published = False
    try:
        plan.project.current(force=True, _locked=locked)
        now = _read_local(plan.project.config, None)
        later += [str(name) for name in sorted(now.keys() | plan.folder.keys())
                  if name not in managed and now.get(name) != plan.folder.get(name)]
    except tracking.SelectionPublished:
        published = True
    except Exception:  # Kontor is back, so a later mistake in the folder is only reported.
        broken = True
    text = ["The previous fleet is back in Kontor."]
    if later:
        text.append("These files changed again during the update and stay as they are now: "
                    f"{', '.join(later)}. New work follows them.")
    if published:
        text.append("The configuration folder has been restored, but its project selector "
                    "could not be confirmed on disk. Run the same command again to retry.")
    elif broken:
        text.append("The configuration folder has another mistake and cannot be selected. "
                    "Correct it and run again.")
    if not later and not broken and not published:
        text.append("The configuration folder is back too.")
    return " ".join([*text, f"Your edits are in {aside}"])


def execute(plan: Plan, approval: str, *, locked: bool = False) -> dict:
    """Move the service to exactly the approved files, or back to the previous ones."""
    _require(approval == plan.approval, "The approval belongs to another change.")
    lock = plan.project.state / "enrollment"
    lock.mkdir(mode=0o700, exist_ok=True)
    outer = contextlib.nullcontext() if locked else tracking.selection_lock(lock / "lock")
    with outer:
        _require(
            plan.current() and _load(plan.service.folder) == plan.copies,
            "The files changed after the check. Run it again.",
        )
        try:
            plan.project.recover_pending(_locked=locked)
        except (ValueError, OSError) as reason:
            raise ApplyError(_reason(reason)) from None
        try:
            _, active = _target(plan.service, plan.realm).current()
        except replica._Hold as reason:
            raise ApplyError(f"Kontor did not accept this change: {reason}.") from None
        _require(active["source_bundle_hash"] == plan.bundle,
                 "Another fleet became active after the check. Run it again.")
        restarted = False
        try:
            _activate(
                plan, plan.project.config, _sha(plan.files[_FLEET]), _sha(plan.files[_ENTRY])
            )
            _copy(plan, plan.files)
            _require(_load(plan.service.folder) == plan.files,
                     "Service settings changed during the update.")
            if plan.restart:
                restarted = True
                plan.service.restart(plan.realm)
            for role, change in plan.roles.items():
                if role.startswith("leadership/") and change["after"] != "none":
                    _route(plan.project.config, role)
            _require(plan.current(), "The files changed during the update.")
            pin = plan.project.current(force=True, _locked=locked)
            _require(pin.name == plan.snapshot, "The files changed during the update.")
        except BaseException as reason:
            reason_text = (
                "The new selection could not be confirmed on disk."
                if isinstance(reason, tracking.SelectionPublished)
                else _reason(reason)
            )
            try:
                with _ignore_stops():
                    outcome = _undo(plan, restarted=restarted, locked=locked)
            except BaseException as failure:
                raise ApplyError(
                    f"{reason_text} The previous fleet could NOT be restored: "
                    f"{_reason(failure)} Run the same command again to see what is active."
                ) from None
            raise ApplyError(f"{reason_text} {outcome}") from None
    return dict(status="applied", snapshot=pin.name, policy_hash=_sha(plan.files[_FLEET]),
                roles=len(plan.roles), restarted=plan.restart)


def _reason(error: BaseException) -> str:
    """Return a short refusal reason without host values or secrets."""
    if isinstance(error, (ApplyError, direct.DirectRouteError, tracking.SelectionError,
                          guidance.GuidanceError)):
        return str(error)
    if isinstance(error, ValueError):
        text = str(error)
        if text and len(text) <= 300 and "\n" not in text and "\r" not in text:
            return text
        return "The operation was refused."
    if isinstance(error, OSError):
        text = error.strerror or "The operating system refused the operation."
        if error.filename is not None:
            return f"{text}: {error.filename}"
        return text
    if isinstance(error, sqlite3.Error):
        return "The local record could not be read or written."
    if isinstance(error, direct.yaml.YAMLError):
        return "Invalid YAML configuration."
    if isinstance(error, KeyboardInterrupt):
        return "Stopped."
    return f"Unexpected {type(error).__name__}."


def watcher_setting(folder: Path) -> tuple[str | None, str | None] | None:
    """Read direct_delivery.watcher from the project's orchestration/tooling.yml."""
    settings = folder / "orchestration/tooling.yml"
    try:
        data = _regular(settings)
    except FileNotFoundError:
        return None
    named = direct._mapping(_yaml(data).get("direct_delivery", {})).get("watcher")
    if named is None:
        return None
    named = direct._mapping(named)
    label = named.get("label")
    return (
        guidance._text(label) if label is not None else None,
        guidance._text(named.get("schema", watcher._SCHEMA)),
    )


def observer(project: Project) -> watcher.Watcher | None:
    """The watcher that the project setting names, or none."""
    setting = watcher_setting(project.config)
    if setting is None:
        return None
    label, schema = setting
    return watcher.Watcher(
        project,
        watcher.LaunchAgent(guidance._text(label), config=project.config),
        schema=schema,
    )


def watched(owner: watcher.Watcher, pin: Path) -> tuple[int, int]:
    """Count the approved roles that the existing watch permission still covers."""
    grant, token = owner.read_grant()
    roles = grant["bindings"]
    return sum(owner.registration(pin, role) == token for role in roles), len(roles)


def command(
    config: Path,
    *,
    approval: str | None = None,
    owner: watcher.Watcher | None = None,
    show: Callable[[str], None],
    ask: Callable[[str], bool] | None = None,
) -> dict:
    """Show the change, get one decision for exactly that change, then apply it."""
    plan = prepare(config)
    for line in plan.lines():
        show(line)
    result = dict(status="unchanged")
    if plan.nothing:
        # An interrupted run or another edited setting can leave an old selection.
        plan.project.current(force=True)
    else:
        if approval is None:
            if ask is None:
                return dict(status="approval_required", approval=plan.approval)
            if not ask("Apply this change?"):
                return dict(status="cancelled")
            approval = plan.approval
        with stops_undo():
            result = execute(plan, approval)
        show("Done. Kontor runs this fleet now.")
    try:
        owner = owner or observer(plan.project)
        if owner is not None:
            count, total = watched(owner, plan.project.selected())
            result.update(watched=count, approved=total)
            show(f"{count} of {total} approved roles are watched.")
    except Exception:  # The fleet is already active. A count never turns that into a failure.
        result.update(watched=None)
        show("The watch permission could not be read.")
    return result

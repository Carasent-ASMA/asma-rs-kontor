"""Standalone operation, independent project roots and immutable recovery inputs."""

from pathlib import Path
import contextlib
import errno
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from types import SimpleNamespace

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import project as project_module  # noqa: E402
from kontor_fleet.project import Project, SelectionError, _fleet  # noqa: E402
from kontor_fleet.__main__ import main  # noqa: E402


def git(path, *args):
    return subprocess.check_output(
        [
            "git",
            "-C",
            str(path),
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            *args,
        ],
        text=True,
    ).strip()


def configure(folder, key):
    (folder / "orchestration").mkdir(parents=True)
    file = folder / "orchestration/orchestration.yml"
    file.write_text(
        yaml.safe_dump(
            dict(
                schema_version=1,
                fleet="orchestration/fleet.yml",
                project=dict(
                    key=key,
                    fleet="orchestration/fleet.yml",
                    resource_roots={"project": "org/" + key},
                ),
            )
        )
    )
    shutil.copyfile(
        ROOT / "config/examples/orchestration/fleet.yml",
        folder / "orchestration/fleet.yml",
    )
    return folder


@pytest.fixture
def projects(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    return (
        configure(tmp_path / "one" / "configs", "ONE"),
        configure(tmp_path / "elsewhere" / "policy", "TWO"),
    )


@contextlib.contextmanager
def fixed_umask(mask: int):
    real = os.umask
    previous = real(mask)

    def forbidden(_):
        raise AssertionError("the process umask must not change")

    os.umask = forbidden
    try:
        yield
    finally:
        os.umask = real
        real(previous)


def assert_private_local_pin(pin: Path) -> None:
    history = pin.parent
    assert history.name == "history" and history.is_dir() and not history.is_symlink()
    assert stat.S_IMODE(history.lstat().st_mode) == 0o700
    assert pin.is_dir() and not pin.is_symlink()
    for entry in [pin, *pin.rglob("*")]:
        info = entry.lstat()
        if stat.S_ISDIR(info.st_mode):
            assert stat.S_IMODE(info.st_mode) == 0o700, (entry, oct(info.st_mode))
        elif stat.S_ISREG(info.st_mode):
            assert stat.S_IMODE(info.st_mode) == 0o400, (entry, oct(info.st_mode))
        else:
            raise AssertionError((entry, oct(info.st_mode)))


def _local_state(root: Path) -> dict:
    rows = {}
    for path in sorted(root.rglob("*")):
        info = os.lstat(path)
        if stat.S_ISLNK(info.st_mode):
            kind, body = "link", os.readlink(path)
        elif stat.S_ISDIR(info.st_mode):
            kind, body = "dir", None
        else:
            kind, body = "file", path.read_bytes()
        rows[str(path.relative_to(root))] = (kind, stat.S_IMODE(info.st_mode), body)
    return rows


def _local_invoke(monkeypatch, capsys, *argv):
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", *map(str, argv)])
    code = main()
    captured = capsys.readouterr()
    return code, captured.out, captured.err


@contextlib.contextmanager
def _os_error_at(monkeypatch, call, target, code):
    real = getattr(os, call)
    hits = []

    def failing(path, *args, **kwargs):
        if not isinstance(path, int) and os.fspath(path) == str(target):
            hits.append(str(path))
            raise OSError(code, os.strerror(code), str(target))
        return real(path, *args, **kwargs)

    with monkeypatch.context() as patched:
        patched.setattr(os, call, failing)
        yield hits


@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_local_bind_edit_reads_and_retry_create_private_snapshots_under_umask(
    tmp_path, monkeypatch, capsys, mask
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    with fixed_umask(mask):
        code, out, err = _local_invoke(monkeypatch, capsys, "--config-dir", config, "bind")
        assert code == 0, (out, err)
        pin = Path(json.loads(out)["config_dir"])
        assert json.loads(out)["snapshot"] == pin.name
        project = Project(config)
        assert project.selected() == pin and project.current() == pin
        assert_private_local_pin(pin)
        before = _local_state(state)
        code, out, err = _local_invoke(monkeypatch, capsys, "--config-dir", config, "show")
        assert code == 0, (out, err)
        shown = json.loads(out)
        assert shown["config_dir"] == str(pin) and shown["snapshot"] == pin.name
        assert project.selected() == pin
        assert _local_state(state) == before

        fleet = config / "orchestration/fleet.yml"
        fleet.write_text(fleet.read_text() + "\n# edited\n")
        code, out, err = _local_invoke(
            monkeypatch, capsys, "--config-dir", config, "show", "--sync"
        )
        assert code == 0, (out, err)
        newest = json.loads(out)
        new_pin = Path(newest["config_dir"])
        assert new_pin != pin and newest["snapshot"] == new_pin.name
        assert project.selected() == new_pin
        assert project.retained(pin.name) == pin
        assert_private_local_pin(pin)
        assert_private_local_pin(new_pin)

        code, out, err = _local_invoke(monkeypatch, capsys, "--config-dir", config, "bind")
        assert code == 0, (out, err)
        assert Path(json.loads(out)["config_dir"]) == new_pin
        assert_private_local_pin(new_pin)


@pytest.mark.parametrize(
    ("first", "later"),
    [
        (0o002, 0o022),
        (0o022, 0o002),
        (0o022, 0o000),
        (0o002, 0o000),
        (0o000, 0o022),
    ],
    ids=["002-022", "022-002", "022-000", "002-000", "000-022"],
)
def test_local_snapshot_retry_across_umasks_keeps_prior_pin_and_modes(
    tmp_path, monkeypatch, capsys, first, later
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    with fixed_umask(first):
        code, out, err = _local_invoke(monkeypatch, capsys, "--config-dir", config, "bind")
        assert code == 0, (out, err)
        old = Path(json.loads(out)["config_dir"])
        assert_private_local_pin(old)
    fleet = config / "orchestration/fleet.yml"
    fleet.write_text(fleet.read_text() + "\n# edited\n")
    with fixed_umask(later):
        code, out, err = _local_invoke(
            monkeypatch, capsys, "--config-dir", config, "show", "--sync"
        )
        assert code == 0, (out, err)
        new = Path(json.loads(out)["config_dir"])
        assert new != old and Project(config).selected() == new
        assert_private_local_pin(old)
        assert_private_local_pin(new)
        before = _local_state(state)
        code, out, err = _local_invoke(monkeypatch, capsys, "--config-dir", config, "show")
        assert code == 0, (out, err)
        assert json.loads(out)["config_dir"] == str(new)
        assert _local_state(state) == before
    with fixed_umask(0o022):
        code, out, err = _local_invoke(monkeypatch, capsys, "--config-dir", config, "bind")
        assert code == 0, (out, err)
        assert Path(json.loads(out)["config_dir"]) == new
    assert Project(config).retained(old.name) == old
    assert_private_local_pin(old)
    assert_private_local_pin(new)


def test_unsafe_local_snapshot_is_preserved_and_rebuilt_after_move_aside(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    old = project.bind()
    fleet = config / "orchestration/fleet.yml"
    fleet.write_text(fleet.read_text() + "\n# edited\n")
    unsafe = project.current(force=True)
    assert unsafe != old
    defaults = project.state / "defaults.json"
    defaults.write_text('{"schema_version": 1}\n')
    defaults.chmod(0o600)
    proof = root / "proof"
    proof.mkdir(mode=0o700)
    amendment = proof / "DIRECT-SUPERVISION.json"
    amendment.write_text('{"status": "active"}\n')
    amendment.chmod(0o600)
    origin = project.local_watch_origin(unsafe, retained=False)
    for entry in [unsafe, *unsafe.rglob("*")]:
        if entry.is_dir():
            entry.chmod(0o775)
    record = project.record.read_bytes()
    selector = project.selector.read_bytes()
    old_tree = _local_state(old)
    unsafe_tree = _local_state(unsafe)
    entries = sorted(path.name for path in project.history.iterdir())
    for action in (
        project.selected,
        lambda: project.retained(unsafe.name),
        project.current,
        project.bind,
    ):
        with pytest.raises(SelectionError, match="Unsafe saved snapshot preserved at") as raised:
            action()
        assert str(unsafe) in str(raised.value)
        assert "move it aside" in str(raised.value)
    assert stat.S_IMODE(unsafe.lstat().st_mode) == 0o775
    assert _local_state(unsafe) == unsafe_tree
    assert _local_state(old) == old_tree
    assert project.record.read_bytes() == record
    assert project.selector.read_bytes() == selector
    assert defaults.read_bytes() == b'{"schema_version": 1}\n'
    assert amendment.read_bytes() == b'{"status": "active"}\n'
    with pytest.raises(SelectionError, match="Unsafe saved snapshot preserved at"):
        project.local_watch_origin(unsafe, retained=False)

    aside = root / "aside"
    aside.mkdir(mode=0o700)
    unsafe.rename(aside / unsafe.name)
    with fixed_umask(0o002):
        rebuilt = project.bind()
    assert rebuilt == unsafe
    assert _local_state(aside / unsafe.name) == unsafe_tree
    assert_private_local_pin(rebuilt)
    assert _local_state(old) == old_tree
    assert project.record.read_bytes() == record
    assert project.selector.read_bytes() == selector
    assert project.retained(old.name) == old
    assert defaults.read_bytes() == b'{"schema_version": 1}\n'
    assert amendment.read_bytes() == b'{"status": "active"}\n'
    assert project.local_watch_origin(rebuilt, retained=False) == origin
    assert sorted(path.name for path in project.history.iterdir()) == entries


def test_local_sync_after_edit_rebuilds_moved_aside_unsafe_snapshot(
    tmp_path, monkeypatch, capsys
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    old = project.bind()
    fleet = config / "orchestration/fleet.yml"
    fleet.write_text(fleet.read_text() + "\n# edited\n")
    unsafe = project.current(force=True)
    assert unsafe != old
    origin = project.local_watch_origin(unsafe, retained=False)
    record = project.record.read_bytes()
    selector = project.selector.read_bytes()
    old_tree = _local_state(old)
    for entry in [unsafe, *unsafe.rglob("*")]:
        if entry.is_dir():
            entry.chmod(0o775)
    unsafe_tree = _local_state(unsafe)
    code, out, err = _local_invoke(
        monkeypatch, capsys, "--config-dir", config, "show", "--sync"
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "Unsafe saved snapshot preserved at" in err and "move it aside" in err
    assert _local_state(unsafe) == unsafe_tree
    assert project.record.read_bytes() == record
    assert project.selector.read_bytes() == selector
    aside = root / "aside"
    aside.mkdir(mode=0o700)
    unsafe.rename(aside / unsafe.name)
    with fixed_umask(0o002):
        code, out, err = _local_invoke(
            monkeypatch, capsys, "--config-dir", config, "show", "--sync"
        )
        assert code == 0, (out, err)
        shown = json.loads(out)
        assert Path(shown["config_dir"]) == unsafe and shown["snapshot"] == unsafe.name
        assert_private_local_pin(unsafe)
        assert project.selected() == unsafe
        assert project.record.read_bytes() == record
        assert project.selector.read_bytes() == selector
        assert _local_state(old) == old_tree
        assert _local_state(aside / unsafe.name) == unsafe_tree
        assert project.local_watch_origin(unsafe, retained=False) == origin


def test_failed_first_bind_unsafe_local_snapshot_moves_aside_and_rebuilds(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    pin = project.bind()
    pin.chmod(0o775)
    project.record.unlink()
    project.selector.unlink()
    unsafe_tree = _local_state(pin)
    with pytest.raises(SelectionError, match="Unsafe saved snapshot preserved at"):
        project.bind()
    assert not project.record.exists() and not project.selector.exists()
    assert stat.S_IMODE(pin.lstat().st_mode) == 0o775
    assert _local_state(pin) == unsafe_tree
    aside = root / "left-by-failed-first-bind"
    aside.mkdir(mode=0o700)
    pin.rename(aside / pin.name)
    with fixed_umask(0o002):
        rebuilt = project.bind()
    assert rebuilt == pin and project.selected() == pin
    assert _local_state(aside / pin.name) == unsafe_tree
    assert_private_local_pin(rebuilt)
    assert project.retained(rebuilt.name) == rebuilt


def _interrupt_local_publication(project, monkeypatch, *, shared=None, rebind=False):
    real_replace = os.replace

    def fail_selector(source, target, *args, **kwargs):
        if Path(target).name == "selected":
            raise OSError(errno.ENOSPC, "No space left on device")
        return real_replace(source, target, *args, **kwargs)

    with monkeypatch.context() as local:
        local.setattr(os, "replace", fail_selector)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind(shared=shared, rebind=rebind)


def _damage_local_pin(pin, damage):
    if damage == "unsafe":
        pin.chmod(0o775)
    elif damage in ("modified", "truncated"):
        target = pin / "orchestration/fleet.yml"
        target.chmod(0o600)
        target.write_text("damaged: true\n" if damage == "modified" else "")
        target.chmod(0o400)
    else:
        raise AssertionError(damage)


def _remove_local_pin(pin):
    for entry in [pin, *pin.rglob("*")]:
        entry.chmod(0o700 if entry.is_dir() else 0o600)
    shutil.rmtree(pin)


def _pending_world(tmp_path, monkeypatch, kind, profile="healthy", nested=False):
    """Build an interrupted local publication with a chosen pending state."""
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    if nested:
        extra = config / "orchestration/extra"
        extra.mkdir(parents=True)
        (extra / "goals.yml").write_text("schema_version: 1\n")
    project = Project(config)
    shared = None
    old = None
    if kind == "enrolled-rebind":
        old = project.bind()
        shared = root / "shared.yml"
        shared.write_bytes(
            (config / "orchestration/fleet.yml").read_bytes() + b"\n# shared\n"
        )
        _interrupt_local_publication(project, monkeypatch, shared=shared, rebind=True)

        def retry():
            return project.bind(shared=shared, rebind=True)

        changed = shared
    else:
        _interrupt_local_publication(project, monkeypatch)

        def retry():
            return project.bind()

        changed = config / "orchestration/fleet.yml"
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = root / "kept-intact-copy"
    if profile == "empty":
        pin.rename(aside)
        pin.mkdir(mode=0o700)
    elif profile == "edited":
        changed.write_bytes(changed.read_bytes() + b"\n# edited after interruption\n")
    return SimpleNamespace(
        root=root,
        state=state,
        config=config,
        project=project,
        shared=shared,
        old=old,
        record=record,
        digest=digest,
        pin=pin,
        aside=aside,
        retry=retry,
        changed=changed,
    )


def _observers(monkeypatch, world):
    """Record staging and replacement attempts aimed at the pending pin."""
    staging = []
    attempts = []
    real_temp = tempfile.TemporaryDirectory
    real_rename = Path.rename

    def observe_temp(*args, **kwargs):
        if kwargs.get("dir") == world.project.history:
            staging.append(True)
        return real_temp(*args, **kwargs)

    def observe_rename(path, target):
        if target == world.pin:
            attempts.append(True)
        return real_rename(path, target)

    monkeypatch.setattr(tempfile, "TemporaryDirectory", observe_temp)
    monkeypatch.setattr(Path, "rename", observe_rename)
    return staging, attempts


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
@pytest.mark.parametrize("profile", ["healthy", "empty", "edited"])
@pytest.mark.parametrize("op", ["bind", "sync"])
@pytest.mark.parametrize("code", [errno.EIO, errno.EACCES, errno.EPERM])
@pytest.mark.parametrize("duration", ["once", "persistent"])
def test_pending_pin_lstat_faults_never_replace_or_stage(
    tmp_path, monkeypatch, kind, profile, op, code, duration
):
    world = _pending_world(tmp_path, monkeypatch, kind, profile)
    before = _local_state(world.state)
    aside_before = _local_state(world.aside) if os.path.lexists(world.aside) else None
    original_inode = world.pin.lstat().st_ino
    original_mode = stat.S_IMODE(world.pin.lstat().st_mode)
    hits = []
    real_lstat = Path.lstat

    def fail_lstat(self):
        if self == world.pin:
            hits.append(1)
            if duration == "persistent" or len(hits) == 1:
                raise OSError(code, os.strerror(code), str(self))
        return real_lstat(self)

    def action():
        return world.retry() if op == "bind" else world.project.current(force=True)

    with monkeypatch.context() as patched:
        patched.setattr(Path, "lstat", fail_lstat)
        staging, attempts = _observers(patched, world)
        for _ in range(2 if duration == "persistent" else 1):
            with pytest.raises(OSError) as raised:
                action()
            assert raised.value.errno == code
            text = str(raised.value)
            assert "move it aside" not in text
            assert "Invalid configuration history" not in text
            assert _local_state(world.state) == before
            assert staging == [] and attempts == []
            if aside_before is not None:
                assert _local_state(world.aside) == aside_before
    assert len(hits) >= (2 if duration == "persistent" else 1)
    assert world.pin.lstat().st_ino == original_inode
    assert stat.S_IMODE(world.pin.lstat().st_mode) == original_mode
    if profile == "empty":
        with pytest.raises(SelectionError) as refused:
            action()
        text = str(refused.value)
        assert str(world.pin) in text and "move it aside" in text
        assert "configuration history preserved at" in text
        assert _local_state(world.state) == before
        empty_backup = world.root / "left-empty-dir"
        world.pin.rename(empty_backup)
        result = action()
        assert result == world.pin
        assert_private_local_pin(world.pin)
        assert not list(empty_backup.iterdir())
        assert stat.S_IMODE(empty_backup.lstat().st_mode) == 0o700
    else:
        result = action()
        if profile == "edited":
            assert result != world.pin
            assert world.project.retained(world.digest) == world.pin
            assert_private_local_pin(world.pin)
        else:
            assert result == world.pin
        assert_private_local_pin(result)
    record = json.loads(world.project.record.read_text())
    assert "pending_snapshot" not in record
    assert world.project.selected() == result
    assert world.project.selector.read_text() == f"{result}\n"
    if world.old is not None:
        assert world.project.retained(world.old.name) == world.old
        assert_private_local_pin(world.old)
    if aside_before is not None:
        assert _local_state(world.aside) == aside_before


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
@pytest.mark.parametrize("op", ["bind", "sync"])
@pytest.mark.parametrize(
    "cause", ["missing", "linked", "unsafe-mode", "lstat-eio", "lstat-eacces"]
)
def test_pending_unverified_history_holds_without_creating_or_advice(
    tmp_path, monkeypatch, kind, op, cause
):
    world = _pending_world(tmp_path, monkeypatch, kind)
    history = world.project.history
    kept = world.root / "history-kept"
    kept_before = None
    code = errno.EIO if cause == "lstat-eio" else errno.EACCES
    if cause == "missing":
        history.rename(kept)
        kept_before = _local_state(kept)
    elif cause == "linked":
        history.rename(kept)
        kept_before = _local_state(kept)
        history.symlink_to(kept, target_is_directory=True)
    elif cause == "unsafe-mode":
        history.chmod(0o775)
    before = _local_state(world.state)

    def action():
        return world.retry() if op == "bind" else world.project.current(force=True)

    with monkeypatch.context() as patched:
        staging, attempts = _observers(patched, world)
        if cause.startswith("lstat-"):
            real = Path.lstat

            def fail_lstat(self):
                if self == history:
                    raise OSError(code, os.strerror(code), str(self))
                return real(self)

            patched.setattr(Path, "lstat", fail_lstat)
        for _ in range(2 if cause.startswith("lstat-") else 1):
            if cause.startswith("lstat-"):
                with pytest.raises(OSError) as raised:
                    action()
                assert raised.value.errno == code
                text = str(raised.value)
            else:
                with pytest.raises(SelectionError) as raised:
                    action()
                text = str(raised.value)
                if cause == "missing":
                    assert "Project history is missing at" in text
                    assert str(history) in text
                elif cause == "linked":
                    assert "Linked configuration history preserved at" in text
                else:
                    assert "Expected private project state." in text
            assert "move it aside" not in text
            assert _local_state(world.state) == before
            assert staging == [] and attempts == []
        if kept_before is not None:
            assert _local_state(kept) == kept_before
    if cause == "missing":
        kept.rename(history)
    elif cause == "linked":
        history.unlink()
        kept.rename(history)
    elif cause == "unsafe-mode":
        history.chmod(0o700)
    assert action() == world.pin
    assert_private_local_pin(world.pin)
    assert "pending_snapshot" not in json.loads(world.project.record.read_text())


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
@pytest.mark.parametrize("op", ["bind", "sync"])
def test_intact_pending_then_changed_input_finishes_then_publishes_new(
    tmp_path, monkeypatch, kind, op
):
    world = _pending_world(tmp_path, monkeypatch, kind)
    old_tree = _local_state(world.pin)
    old_mode = stat.S_IMODE(world.pin.lstat().st_mode)
    world.changed.write_bytes(world.changed.read_bytes() + b"\n# later edit\n")
    result = world.retry() if op == "bind" else world.project.current(force=True)
    assert result != world.pin
    assert world.project.retained(world.digest) == world.pin
    assert _local_state(world.pin) == old_tree
    assert stat.S_IMODE(world.pin.lstat().st_mode) == old_mode
    assert_private_local_pin(world.pin)
    assert_private_local_pin(result)
    assert "pending_snapshot" not in json.loads(world.project.record.read_text())
    assert world.project.selected() == result
    assert world.project.selector.read_text() == f"{result}\n"
    if world.old is not None:
        assert world.project.retained(world.old.name) == world.old
        assert_private_local_pin(world.old)


@pytest.mark.parametrize("appears", ["empty-dir", "full-dir", "file", "link"])
def test_pending_snapshot_appearing_during_repair_is_refused(
    tmp_path, monkeypatch, appears
):
    world = _pending_world(tmp_path, monkeypatch, "first-bind")
    world.pin.rename(world.aside)
    aside_tree = _local_state(world.aside)
    record_before = world.project.record.read_bytes()
    real_identity = project_module._identity
    fired = []

    def identity_with_appearance(root):
        value = real_identity(root)
        if (
            not fired
            and root.parent.parent == world.project.history
            and not os.path.lexists(world.pin)
        ):
            fired.append(True)
            if appears == "file":
                world.pin.write_text("late")
            elif appears == "link":
                world.pin.symlink_to(world.aside)
            else:
                world.pin.mkdir(mode=0o700)
                if appears == "full-dir":
                    (world.pin / "late.yml").write_text("a: 1\n")
        return value

    with monkeypatch.context() as patched:
        patched.setattr(project_module, "_identity", identity_with_appearance)
        with pytest.raises(SelectionError) as raised:
            world.project.current(force=True)
    assert fired
    text = str(raised.value)
    assert "Saved snapshot appeared during recovery at" in text
    assert str(world.pin) in text and "move it aside" in text
    assert world.project.record.read_bytes() == record_before
    assert not world.project.selector.exists()
    assert os.path.lexists(world.pin)
    assert _local_state(world.aside) == aside_tree
    appeared_backup = world.root / "left-appeared"
    world.pin.rename(appeared_backup)
    assert world.project.current(force=True) == world.pin
    assert_private_local_pin(world.pin)
    assert os.path.lexists(appeared_backup)
    assert _local_state(world.aside) == aside_tree


def test_pending_snapshot_appearing_before_staging_is_refused(tmp_path, monkeypatch):
    world = _pending_world(tmp_path, monkeypatch, "first-bind")
    world.pin.rename(world.aside)
    aside_tree = _local_state(world.aside)
    record_before = world.project.record.read_bytes()
    original = project_module.Project._pending_files
    fired = []

    def pending_files_then_appear(self, source, pending):
        result = original(self, source, pending)
        if self is world.project and not fired:
            fired.append(True)
            world.pin.mkdir(mode=0o700)
        return result

    with monkeypatch.context() as patched:
        patched.setattr(project_module.Project, "_pending_files", pending_files_then_appear)
        staging, attempts = _observers(patched, world)
        with pytest.raises(SelectionError) as raised:
            world.project.current(force=True)
    assert fired
    text = str(raised.value)
    assert "Saved snapshot appeared during recovery at" in text
    assert str(world.pin) in text and "move it aside" in text
    assert staging == [] and attempts == []
    assert world.project.record.read_bytes() == record_before
    assert not world.project.selector.exists()
    assert world.pin.is_dir() and not world.pin.is_symlink()
    assert _local_state(world.aside) == aside_tree
    appeared_backup = world.root / "left-appeared-before-staging"
    world.pin.rename(appeared_backup)
    assert world.project.current(force=True) == world.pin
    assert_private_local_pin(world.pin)
    assert os.path.lexists(appeared_backup)
    assert _local_state(world.aside) == aside_tree


def test_unreadable_snapshot_content_keeps_real_error_without_advice(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "config", "ONE"))
    pin = project.bind()
    before = _local_state(project.state)
    target = pin / "orchestration/fleet.yml"
    original = Path.read_bytes

    def fail_target(self):
        if self == target:
            raise PermissionError(errno.EACCES, os.strerror(errno.EACCES))
        return original(self)

    with monkeypatch.context() as patched:
        patched.setattr(Path, "read_bytes", fail_target)
        with pytest.raises(PermissionError) as raised:
            project.selected()
    assert raised.value.errno == errno.EACCES
    text = str(raised.value)
    assert str(target) in text
    assert "move it aside" not in text
    assert "Invalid configuration history" not in text
    assert _local_state(project.state) == before


@pytest.mark.parametrize(
    "state", ["published", "pending"]
)
@pytest.mark.parametrize(
    "call, relative",
    [
        ("stat", None),
        ("stat", "orchestration/fleet.yml"),
        ("lstat", "orchestration/tooling.yml"),
        ("scandir", "orchestration/extra"),
    ],
    ids=["stat-snapshot", "stat-fleet", "lstat-optional-tooling", "scandir-nested"],
)
@pytest.mark.parametrize("code", [errno.EIO, errno.EACCES])
def test_snapshot_inspection_errors_propagate_with_path_without_advice(
    tmp_path, monkeypatch, state, call, relative, code
):
    if state == "published":
        root = tmp_path.resolve()
        state_root = root / "state"
        state_root.mkdir(mode=0o700)
        monkeypatch.setenv("XDG_STATE_HOME", str(state_root))
        config = configure(root / "config", "ONE")
        extra = config / "orchestration/extra"
        extra.mkdir(parents=True)
        (extra / "goals.yml").write_text("schema_version: 1\n")
        project = Project(config)
        pin = project.bind()
        assert project.selected() == pin
    else:
        world = _pending_world(tmp_path, monkeypatch, "first-bind", nested=True)
        project, pin = world.project, world.pin
        assert "pending_snapshot" in json.loads(project.record.read_text())
    target = pin / relative if relative else pin
    before_state = _local_state(project.state)
    record_before = project.record.read_bytes()
    selector_before = (
        project.selector.read_bytes() if os.path.lexists(project.selector) else None
    )
    history_before = sorted(path.name for path in project.history.iterdir())
    with _os_error_at(monkeypatch, call, target, code) as hits:
        for action in (
            project.selected,
            lambda: project.retained(pin.name),
            lambda: project.current(force=True),
        ):
            with pytest.raises(OSError) as raised:
                action()
            assert raised.value.errno == code
            text = str(raised.value)
            assert str(target) in text
            assert "move it aside" not in text
            assert "Invalid configuration history" not in text
            assert "configuration history preserved at" not in text.lower()
            assert project.record.read_bytes() == record_before
            assert (
                project.selector.read_bytes()
                if os.path.lexists(project.selector)
                else None
            ) == selector_before
            assert sorted(path.name for path in project.history.iterdir()) == history_before
        assert hits
    assert _local_state(project.state) == before_state
    if state == "published":
        assert project.selected() == pin and project.retained(pin.name) == pin
        assert project.current(force=True) == pin
        assert _local_state(project.state) == before_state
    else:
        assert project.current(force=True) == pin
        assert "pending_snapshot" not in json.loads(project.record.read_text())
        assert project.selected() == pin and project.retained(pin.name) == pin
        assert project.selector.read_text() == f"{pin}\n"
        assert_private_local_pin(pin)


@pytest.mark.parametrize("stage", ["first-bind", "edited-sync"])
def test_unreadable_local_subfolder_blocks_publication_and_retries(
    tmp_path, monkeypatch, stage
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    extra = config / "orchestration/extra"
    if stage == "first-bind":
        extra.mkdir()
        (extra / "goals.yml").write_text("schema_version: 1\n")
        original_mode = stat.S_IMODE(extra.lstat().st_mode)
        extra.chmod(0o000)
        try:
            with pytest.raises(PermissionError) as raised:
                project.bind()
        finally:
            extra.chmod(original_mode)
        assert raised.value.errno == errno.EACCES
        text = str(raised.value)
        assert str(extra) in text
        assert "move it aside" not in text
        assert not project.record.exists()
        assert not os.path.lexists(project.selector)
        assert not project.history.exists()
        assert not any(path.is_file() for path in state.rglob("*"))
        pin = project.bind()
    else:
        first = project.bind()
        first_tree = _local_state(first)
        state_before = _local_state(state)
        extra.mkdir()
        (extra / "goals.yml").write_text("schema_version: 1\n")
        original_mode = stat.S_IMODE(extra.lstat().st_mode)
        extra.chmod(0o000)
        try:
            with pytest.raises(PermissionError) as raised:
                project.current(force=True)
        finally:
            extra.chmod(original_mode)
        assert raised.value.errno == errno.EACCES
        text = str(raised.value)
        assert str(extra) in text
        assert "move it aside" not in text
        assert _local_state(state) == state_before
        assert project.selected() == first and project.retained(first.name) == first
        assert _local_state(first) == first_tree
        pin = project.current(force=True)
        assert pin != first
        assert project.retained(first.name) == first
        assert _local_state(first) == first_tree
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert project.selected() == pin
    assert project.selector.read_text() == f"{pin}\n"
    assert project.retained(pin.name) == pin
    assert_private_local_pin(pin)
    assert "pending_snapshot" not in json.loads(project.record.read_text())


@pytest.mark.parametrize("pin_state", ["intact", "absent"])
def test_unreadable_local_enumeration_blocks_pending_recovery_and_retries(
    tmp_path, monkeypatch, pin_state
):
    world = _pending_world(tmp_path, monkeypatch, "enrolled-rebind", nested=True)
    assert world.old is not None
    old = world.old
    old_tree = _local_state(old)
    pending_tree = _local_state(world.pin)
    aside_tree = None
    if pin_state == "absent":
        world.pin.rename(world.aside)
        aside_tree = _local_state(world.aside)
    record_before = world.project.record.read_bytes()
    selector_before = world.project.selector.read_bytes()
    history_before = sorted(path.name for path in world.project.history.iterdir())
    extra = world.config / "orchestration/extra"
    assert extra.is_dir()
    original_mode = stat.S_IMODE(extra.lstat().st_mode)
    extra.chmod(0o000)
    try:
        with pytest.raises(PermissionError) as raised:
            world.project.current(force=True)
        assert raised.value.errno == errno.EACCES
        text = str(raised.value)
        assert str(extra) in text
        assert "move it aside" not in text
        assert world.project.record.read_bytes() == record_before
        assert world.project.selector.read_bytes() == selector_before
        assert sorted(path.name for path in world.project.history.iterdir()) == history_before
        assert _local_state(old) == old_tree
        if pin_state == "intact":
            assert _local_state(world.pin) == pending_tree
        else:
            assert not os.path.lexists(world.pin)
            assert _local_state(world.aside) == aside_tree
        assert "pending_snapshot" in json.loads(world.project.record.read_text())
    finally:
        extra.chmod(original_mode)
    result = world.project.current(force=True)
    assert result == world.pin
    assert "pending_snapshot" not in json.loads(world.project.record.read_text())
    assert world.project.selected() == world.pin
    assert world.project.selector.read_text() == f"{world.pin}\n"
    assert world.project.retained(world.digest) == world.pin
    assert (world.pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert_private_local_pin(world.pin)
    assert world.project.retained(old.name) == old
    assert _local_state(old) == old_tree
    if aside_tree is not None:
        assert _local_state(world.aside) == aside_tree


def test_unreadable_snapshot_enumeration_blocks_retained_and_selected_reads(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    extra = config / "orchestration/extra"
    extra.mkdir(parents=True)
    (extra / "goals.yml").write_text("schema_version: 1\n")
    project = Project(config)
    pin = project.bind()
    before_state = _local_state(project.state)
    record_before = project.record.read_bytes()
    selector_before = project.selector.read_bytes()
    pinned = pin / "orchestration/extra"
    original_mode = stat.S_IMODE(pinned.lstat().st_mode)
    pinned.chmod(0o000)
    try:
        for action in (lambda: project.retained(pin.name), project.selected):
            with pytest.raises(PermissionError) as raised:
                action()
            assert raised.value.errno == errno.EACCES
            text = str(raised.value)
            assert str(pinned) in text
            assert "move it aside" not in text
            assert "configuration history preserved at" not in text.lower()
            assert project.record.read_bytes() == record_before
            assert project.selector.read_bytes() == selector_before
    finally:
        pinned.chmod(original_mode)
    assert project.retained(pin.name) == pin
    assert project.selected() == pin
    assert _local_state(project.state) == before_state


@pytest.mark.parametrize("code", [errno.EIO, errno.EACCES])
def test_included_nested_lstat_fault_blocks_partial_selection_and_retries(
    tmp_path, monkeypatch, code
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    extra = config / "orchestration/extra"
    extra.mkdir()
    target = extra / "goals.yml"
    target.write_text("schema_version: 1\n")
    project = Project(config)
    with _os_error_at(monkeypatch, "lstat", target, code) as hits:
        with pytest.raises(OSError) as raised:
            project.bind()
        assert hits
    assert raised.value.errno == code
    text = str(raised.value)
    assert str(target) in text
    assert "move it aside" not in text
    assert not project.record.exists()
    assert not os.path.lexists(project.selector)
    assert not project.history.exists()
    assert not any(path.is_file() for path in state.rglob("*"))
    pin = project.bind()
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert project.selected() == pin
    assert project.selector.read_text() == f"{pin}\n"
    assert_private_local_pin(pin)
    assert "pending_snapshot" not in json.loads(project.record.read_text())


def test_local_enumeration_excludes_host_and_non_yaml_and_allows_absent_tooling(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    (config / "host.yml").write_text("routes: {}\n")
    (config / "notes.txt").write_text("not configuration\n")
    extra = config / "orchestration/extra"
    extra.mkdir(parents=True)
    (extra / "goals.yml").write_text("schema_version: 1\n")
    project = Project(config)
    pin = project.bind()
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert not (pin / "host.yml").exists()
    assert not (pin / "notes.txt").exists()
    (config / "host.yml").write_text("routes: {changed: true}\n")
    (config / "notes.txt").write_text("changed but still excluded\n")
    assert project.current(force=True) == pin
    tooling = config / "orchestration/tooling.yml"
    assert not tooling.exists()
    tooling.write_text("guidance: {minimum: minimal}\n")
    changed = project.current(force=True)
    assert changed != pin and (changed / "orchestration/tooling.yml").exists()
    tooling.unlink()
    assert project.current(force=True) == pin


@pytest.mark.parametrize(
    "how, expected",
    [
        ("regular-file", "Invalid configuration history preserved at"),
        ("empty-dir", "Modified configuration history preserved at"),
        ("removed-file", "Modified configuration history preserved at"),
        ("extra-file", "Modified configuration history preserved at"),
        ("nested-link", "Modified configuration history preserved at"),
        ("linked", "Linked configuration history preserved at"),
        ("dangling-link", "Linked configuration history preserved at"),
    ],
)
def test_pending_present_damage_forms_are_preserved_with_path_and_advice(
    tmp_path, monkeypatch, how, expected
):
    world = _pending_world(tmp_path, monkeypatch, "first-bind")
    outside = world.root / "outside"
    target = world.pin / "orchestration/fleet.yml"
    if how == "regular-file":
        _remove_local_pin(world.pin)
        world.pin.write_text("not a folder\n")
    elif how == "empty-dir":
        _remove_local_pin(world.pin)
        world.pin.mkdir(mode=0o700)
    elif how == "removed-file":
        target.chmod(0o600)
        target.unlink()
    elif how == "extra-file":
        (world.pin / "extra.yml").write_text("a: 1\n")
    elif how == "nested-link":
        nested = world.pin / "orchestration"
        nested.rename(outside)
        nested.symlink_to(outside, target_is_directory=True)
    elif how == "linked":
        world.pin.rename(outside)
        world.pin.symlink_to(outside, target_is_directory=True)
    else:
        _remove_local_pin(world.pin)
        world.pin.symlink_to(world.root / "nowhere", target_is_directory=True)
    outside_before = _local_state(outside) if outside.exists() else None
    before = _local_state(world.state)
    record_before = world.project.record.read_bytes()
    with pytest.raises(SelectionError, match=expected) as raised:
        world.project.bind()
    text = str(raised.value)
    assert str(world.pin) in text and "move it aside" in text
    assert _local_state(world.state) == before
    assert world.project.record.read_bytes() == record_before
    assert not world.project.selector.exists()
    backup = world.root / "left-damaged"
    world.pin.rename(backup)
    assert world.project.current(force=True) == world.pin
    assert_private_local_pin(world.pin)
    assert os.path.lexists(backup)
    if outside_before is not None:
        assert _local_state(outside) == outside_before


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
@pytest.mark.parametrize("state", ["intact", "missing", "missing-edited"])
@pytest.mark.parametrize("op", ["bind", "sync"])
def test_matching_bind_and_sync_after_case_only_rename(
    tmp_path, monkeypatch, kind, state, op
):
    world = _pending_world(tmp_path, monkeypatch, kind)
    renamed = world.root / "CONFIG"
    world.config.rename(renamed)
    if not world.config.exists():
        pytest.skip("filesystem is case sensitive")
    project = Project(renamed)
    old_pin = world.old
    old_tree = _local_state(old_pin) if old_pin is not None else None
    if state != "intact":
        world.pin.rename(world.aside)
    aside_tree = _local_state(world.aside) if state != "intact" else None
    changed_before = world.changed.read_bytes()
    if state == "missing-edited":
        world.changed.write_bytes(changed_before + b"\n# changed after interruption\n")
    before = _local_state(world.state)

    def action():
        if op == "bind":
            if world.shared is not None:
                return project.bind(shared=world.shared, rebind=True)
            return project.bind()
        return project.current(force=True)

    if state == "missing-edited":
        with pytest.raises(SelectionError) as raised:
            action()
        text = str(raised.value)
        assert "changed" in text and str(world.pin) in text
        assert _local_state(world.state) == before
        assert "pending_snapshot" in json.loads(project.record.read_text())
        world.changed.write_bytes(changed_before)
    result = action()
    assert result == world.pin
    assert_private_local_pin(world.pin)
    record = json.loads(project.record.read_text())
    assert "pending_snapshot" not in record
    assert record["config_dir"] == str(project.config)
    assert project.selector.read_text() == f"{world.pin}\n"
    assert project.selected() == world.pin
    if old_pin is not None:
        assert project.retained(old_pin.name) == old_pin
        assert _local_state(old_pin) == old_tree
        assert_private_local_pin(old_pin)
    if aside_tree is not None:
        assert _local_state(world.aside) == aside_tree


@pytest.mark.parametrize("tamper", ["pending", "folder"])
def test_matching_pending_bind_holds_if_raw_record_changes_between_reads(
    tmp_path, monkeypatch, tamper
):
    world = _pending_world(tmp_path, monkeypatch, "first-bind")
    before = _local_state(world.state)
    real_read = project_module.registration.read
    calls = []

    def racing_read(path, **kwargs):
        value = real_read(path, **kwargs)
        if path == world.project.record:
            calls.append(True)
            if len(calls) == 3:
                value = dict(value)
                if tamper == "pending":
                    value["pending_snapshot"] = "b" * 64
                else:
                    value["config_dir"] = str(world.root)
        return value

    with monkeypatch.context() as patched:
        patched.setattr(project_module.registration, "read", racing_read)
        with pytest.raises(SelectionError, match="interrupted pending publication"):
            world.project.bind()
    assert len(calls) == 3
    assert _local_state(world.state) == before
    assert "pending_snapshot" in json.loads(world.project.record.read_text())


@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_interrupted_first_bind_missing_pending_rebuilds_under_umask(
    tmp_path, monkeypatch, mask
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    _interrupt_local_publication(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    assert_private_local_pin(pin)
    assert not project.selector.exists()
    aside = root / "left-pending-first-bind"
    pin.rename(aside)
    aside_tree = _local_state(aside)
    aside_mode = stat.S_IMODE(aside.lstat().st_mode)

    with fixed_umask(mask):
        rebuilt = project.bind()
    assert rebuilt == pin
    assert_private_local_pin(rebuilt)
    final = json.loads(project.record.read_text())
    assert "pending_snapshot" not in final
    assert final == {k: v for k, v in record.items() if k != "pending_snapshot"}
    assert project.selector.read_text() == f"{pin}\n"
    assert not project.selector.is_symlink()
    assert project.selected() == rebuilt
    assert _local_state(aside) == aside_tree
    assert stat.S_IMODE(aside.lstat().st_mode) == aside_mode
    assert sorted(project.history.iterdir()) == [pin]

    before_repeat = _local_state(state)
    with fixed_umask(mask):
        assert project.bind() == rebuilt
    assert _local_state(state) == before_repeat


@pytest.mark.parametrize("damage", ["unsafe", "modified", "truncated"])
@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_interrupted_first_bind_damaged_pending_preserved_then_rebuilt_after_move_aside(
    tmp_path, monkeypatch, damage, mask
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    _interrupt_local_publication(project, monkeypatch)
    record_bytes = project.record.read_bytes()
    digest = json.loads(record_bytes)["pending_snapshot"]
    pin = project.history / digest
    _damage_local_pin(pin, damage)
    pin_mode = stat.S_IMODE(pin.lstat().st_mode)
    damaged_tree = _local_state(pin)
    expected = (
        "Unsafe saved snapshot preserved at"
        if damage == "unsafe"
        else "Modified configuration history preserved at"
    )
    with fixed_umask(mask):
        with pytest.raises(SelectionError, match=expected) as raised:
            project.bind()
    assert str(pin) in str(raised.value) and "move it aside" in str(raised.value)
    assert stat.S_IMODE(pin.lstat().st_mode) == pin_mode
    assert _local_state(pin) == damaged_tree
    assert project.record.read_bytes() == record_bytes
    assert not project.selector.exists()
    assert sorted(project.history.iterdir()) == [pin]

    aside = root / "left-damaged-pending"
    pin.rename(aside)
    aside_tree = _local_state(aside)
    aside_mode = stat.S_IMODE(aside.lstat().st_mode)
    with fixed_umask(mask):
        rebuilt = project.bind()
    assert rebuilt == pin
    assert_private_local_pin(rebuilt)
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert project.selector.read_text() == f"{pin}\n"
    assert stat.S_IMODE(aside.lstat().st_mode) == aside_mode
    assert _local_state(aside) == aside_tree
    assert sorted(project.history.iterdir()) == [pin]


@pytest.mark.parametrize("damage", ["missing", "unsafe", "modified"])
@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_interrupted_enrolled_rebind_restores_intended_snapshot_settings_and_origin(
    tmp_path, monkeypatch, damage, mask
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    old = project.bind()
    old_tree = _local_state(old)
    old_mode = stat.S_IMODE(old.lstat().st_mode)
    old_selector = project.selector.read_bytes()
    shared = root / "shared.yml"
    shared.write_bytes((config / "orchestration/fleet.yml").read_bytes() + b"\n# shared\n")
    shared_before = shared.read_bytes()
    _interrupt_local_publication(project, monkeypatch, shared=shared, rebind=True)
    record_bytes = project.record.read_bytes()
    record = json.loads(record_bytes)
    digest = record["pending_snapshot"]
    pin = project.history / digest
    assert digest != old.name
    assert record["shared_fleet"] == str(shared)
    assert project.selector.read_bytes() == old_selector
    assert_private_local_pin(pin)
    intended = {k: v for k, v in record.items() if k != "pending_snapshot"}
    origin = project.local_watch_origin(pin, retained=False)

    aside = None
    if damage == "missing":
        _remove_local_pin(pin)
    else:
        _damage_local_pin(pin, damage)
        damaged_mode = stat.S_IMODE(pin.lstat().st_mode)
        damaged_tree = _local_state(pin)
        expected = (
            "Unsafe saved snapshot preserved at"
            if damage == "unsafe"
            else "Modified configuration history preserved at"
        )
        with fixed_umask(mask):
            with pytest.raises(SelectionError, match=expected) as raised:
                project.bind(shared=shared, rebind=True)
        assert str(pin) in str(raised.value) and "move it aside" in str(raised.value)
        assert stat.S_IMODE(pin.lstat().st_mode) == damaged_mode
        assert _local_state(pin) == damaged_tree
        assert project.record.read_bytes() == record_bytes
        assert project.selector.read_bytes() == old_selector
        assert _local_state(old) == old_tree
        assert stat.S_IMODE(old.lstat().st_mode) == old_mode
        aside = root / "left-damaged-rebind"
        pin.rename(aside)
        aside_tree = _local_state(aside)
        aside_mode = stat.S_IMODE(aside.lstat().st_mode)

    with fixed_umask(mask):
        rebuilt = project.bind(shared=shared, rebind=True)
    assert rebuilt == pin
    assert_private_local_pin(rebuilt)
    assert json.loads(project.record.read_text()) == intended
    assert project.selector.read_text() == f"{pin}\n"
    assert shared.read_bytes() == shared_before
    assert _local_state(old) == old_tree
    assert stat.S_IMODE(old.lstat().st_mode) == old_mode
    assert project.retained(old.name) == old
    if aside is not None:
        assert stat.S_IMODE(aside.lstat().st_mode) == aside_mode
        assert _local_state(aside) == aside_tree
    assert project.local_watch_origin(rebuilt, retained=False) == origin
    assert sorted(project.history.iterdir()) == sorted([old, pin])

    before_repeat = _local_state(state)
    with fixed_umask(mask):
        assert project.bind(shared=shared, rebind=True) == rebuilt
    assert _local_state(state) == before_repeat


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
def test_missing_pending_changed_source_is_held_until_exact_settings_restore(
    tmp_path, monkeypatch, kind
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    shared = root / "shared.yml"
    old = None
    if kind == "enrolled-rebind":
        old = project.bind()
        shared.write_bytes((config / "orchestration/fleet.yml").read_bytes() + b"\n# shared\n")
        _interrupt_local_publication(project, monkeypatch, shared=shared, rebind=True)
    else:
        _interrupt_local_publication(project, monkeypatch)
    record_bytes = project.record.read_bytes()
    record = json.loads(record_bytes)
    digest = record["pending_snapshot"]
    pin = project.history / digest
    old_selector = project.selector.read_bytes() if project.selector.exists() else None
    _remove_local_pin(pin)
    if kind == "enrolled-rebind":
        shared_before = shared.read_bytes()
        shared.write_bytes(shared_before + b"\n# changed after interruption\n")
        def retry():
            return project.bind(shared=shared, rebind=True)
    else:
        fleet = config / "orchestration/fleet.yml"
        fleet_before = fleet.read_bytes()
        fleet.write_bytes(fleet_before + b"\n# changed after interruption\n")
        retry = project.bind
    state_before = _local_state(state)
    other_shared = root / "other-shared.yml"
    other_shared.write_bytes((config / "orchestration/fleet.yml").read_bytes())
    for action in (
        retry,
        lambda: project.current(),
        lambda: project.current(force=True),
        lambda: project.bind(shared=other_shared, rebind=True)
        if kind == "first-bind"
        else project.bind(rebind=True),
    ):
        with pytest.raises(SelectionError, match="changed|interrupted|silently replaced"):
            action()
        assert _local_state(state) == state_before
    assert project.record.read_bytes() == record_bytes
    assert not pin.exists()
    if old_selector is None:
        assert not project.selector.exists()
        with pytest.raises(SelectionError, match="Missing saved snapshot"):
            project.selected()
        fleet.write_bytes(fleet_before)
    else:
        assert project.selector.read_bytes() == old_selector
        assert project.retained(old.name) == old
        with pytest.raises(SelectionError, match="Missing saved snapshot"):
            project.selected()
        shared.write_bytes(shared_before)
    rebuilt = retry()
    assert rebuilt == pin
    assert_private_local_pin(rebuilt)
    assert "pending_snapshot" not in json.loads(project.record.read_text())


def test_missing_pending_plain_reads_and_other_project_do_not_repair(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    first = Project(configure(root / "one/config", "ONE"))
    second = Project(configure(root / "two/config", "TWO"))
    second_pin = second.bind()
    second_before = _local_state(second.state)
    _interrupt_local_publication(first, monkeypatch)
    record_bytes = first.record.read_bytes()
    digest = json.loads(record_bytes)["pending_snapshot"]
    pin = first.history / digest
    _remove_local_pin(pin)
    first_before = _local_state(first.state)
    for action in (
        first.selected,
        lambda: first.retained(digest),
    ):
        with pytest.raises((SelectionError, FileNotFoundError)):
            action()
        assert _local_state(first.state) == first_before
    assert second.bind() == second_pin
    assert second.selected() == second_pin
    assert second.current() == second_pin
    assert _local_state(second.state) == second_before
    assert first.record.read_bytes() == record_bytes
    assert not pin.exists()
    assert not first.selector.exists()
    rebuilt = first.current()
    assert rebuilt == pin
    assert_private_local_pin(rebuilt)
    assert first.selected() == pin


@pytest.mark.parametrize(
    "state_kind", ["invalid", "linked", "linked-dangling", "history-linked", "mismatched"]
)
def test_invalid_linked_and_mismatched_pending_snapshots_are_preserved(
    tmp_path, monkeypatch, state_kind
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    _interrupt_local_publication(project, monkeypatch)
    record_bytes = project.record.read_bytes()
    digest = json.loads(record_bytes)["pending_snapshot"]
    pin = project.history / digest
    if state_kind == "invalid":
        value = json.loads(record_bytes)
        value["pending_snapshot"] = "not-a-snapshot-digest"
        project.record.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")
        project.record.chmod(0o600)
        record_bytes = project.record.read_bytes()
        before = _local_state(project.state)
        for action in (
            project.bind,
            lambda: project.current(force=True),
            project.selected,
        ):
            with pytest.raises(SelectionError):
                action()
            assert _local_state(project.state) == before
        return
    copy = root / f"copy-{state_kind}"
    copy_tree = None
    if state_kind == "linked":
        shutil.copytree(pin, copy)
        copy_tree = _local_state(copy)
        _remove_local_pin(pin)
        pin.symlink_to(copy, target_is_directory=True)
        expected = "Linked configuration history preserved at"
    elif state_kind == "linked-dangling":
        _remove_local_pin(pin)
        pin.symlink_to(root / "absent-snapshot", target_is_directory=True)
        copy = root / "absent-snapshot"
        expected = "Linked configuration history preserved at"
    elif state_kind == "history-linked":
        outside = root / "outside-history"
        project.history.rename(outside)
        project.history.symlink_to(outside, target_is_directory=True)
        expected = "Linked configuration history preserved at"
    else:
        other = Project(configure(root / "other/config", "TWO"))
        other_pin = other.bind()
        shutil.copytree(other_pin, copy)
        copy_tree = _local_state(copy)
        _remove_local_pin(pin)
        shutil.copytree(copy, pin)
        expected = "Modified configuration history preserved at"
    before_pin = (
        os.readlink(pin) if pin.is_symlink() else _local_state(pin)
    )
    before_state = _local_state(project.state)
    for action in (
        project.bind,
        lambda: project.current(force=True),
        project.selected,
    ):
        with pytest.raises(SelectionError, match=expected) as raised:
            action()
        if state_kind == "history-linked":
            assert str(project.history) in str(raised.value)
        else:
            assert str(pin) in str(raised.value)
        assert _local_state(project.state) == before_state
    assert project.record.read_bytes() == record_bytes
    assert (
        os.readlink(pin) if pin.is_symlink() else _local_state(pin)
    ) == before_pin
    if copy_tree is not None and state_kind == "linked":
        assert _local_state(copy) == copy_tree
    if state_kind == "mismatched":
        aside = root / "left-mismatched"
        pin.rename(aside)
        aside_tree = _local_state(aside)
        rebuilt = project.bind()
        assert rebuilt == pin and project.selected() == pin
        assert_private_local_pin(rebuilt)
        assert _local_state(aside) == aside_tree


@pytest.mark.parametrize(
    "stage", ["snapshot-write", "snapshot-rename", "selector-write", "record-write"]
)
def test_pending_recovery_further_failure_mid_repair_is_retry_safe(
    tmp_path, monkeypatch, stage
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    _interrupt_local_publication(project, monkeypatch)
    record_bytes = project.record.read_bytes()
    digest = json.loads(record_bytes)["pending_snapshot"]
    pin = project.history / digest
    aside = root / "left-before-mid-repair"
    pin.rename(aside)
    aside_tree = _local_state(aside)
    if stage == "snapshot-write":
        from pathlib import Path as PathType

        real_write = PathType.write_bytes
        fired = False

        def fail_write(path, data):
            nonlocal fired
            if not fired and path.is_relative_to(project.history):
                fired = True
                raise OSError(errno.ENOSPC, "injected snapshot file write failure")
            return real_write(path, data)

        with monkeypatch.context() as local:
            local.setattr(PathType, "write_bytes", fail_write)
            with pytest.raises((OSError, SelectionError)):
                project.bind()
        assert fired
        assert not pin.exists()
        assert list(project.history.iterdir()) == []
        assert project.record.read_bytes() == record_bytes
        assert not project.selector.exists()
    elif stage == "snapshot-rename":
        real_rename = Path.rename
        fired = False

        def fail_rename(path, target):
            nonlocal fired
            if (
                not fired
                and path.name == "config"
                and path.is_relative_to(project.history)
            ):
                fired = True
                raise OSError(errno.ENOSPC, "injected snapshot rename failure")
            return real_rename(path, target)

        with monkeypatch.context() as local:
            local.setattr(Path, "rename", fail_rename)
            with pytest.raises((OSError, SelectionError)):
                project.bind()
        assert fired
        assert not pin.exists()
        assert list(project.history.iterdir()) == []
        assert project.record.read_bytes() == record_bytes
        assert not project.selector.exists()
    elif stage == "selector-write":
        from kontor_fleet import tracking

        with monkeypatch.context() as local:
            local.setattr(
                tracking,
                "write_selection",
                lambda *args: (_ for _ in ()).throw(OSError("injected selector failure")),
            )
            with pytest.raises(SelectionError, match="active.*bind"):
                project.bind()
        assert_private_local_pin(pin)
        assert project.record.read_bytes() == record_bytes
        assert not project.selector.exists()
        assert list(project.history.iterdir()) == [pin]
    else:
        from kontor_fleet import registration

        real_write = registration.write
        fired = False

        def fail_final_record(path, value):
            nonlocal fired
            if (
                not fired
                and "pending_snapshot" not in value
                and "pending_snapshot" in path.read_text()
            ):
                fired = True
                raise OSError(errno.ENOSPC, "injected final record write failure")
            return real_write(path, value)

        with monkeypatch.context() as local:
            local.setattr(registration, "write", fail_final_record)
            with pytest.raises(SelectionError, match="active.*bind"):
                project.bind()
        assert fired
        assert_private_local_pin(pin)
        assert project.selector.read_text() == f"{pin}\n"
        assert project.record.read_bytes() == record_bytes
    rebuilt = project.bind()
    assert rebuilt == pin
    assert_private_local_pin(rebuilt)
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert project.selector.read_text() == f"{pin}\n"
    assert sorted(project.history.iterdir()) == [pin]
    assert _local_state(aside) == aside_tree


@pytest.mark.parametrize("damage", ["history-mode", "modified-content"])
def test_local_history_strict_checks_and_unrelated_faults_stay_refused(
    tmp_path, monkeypatch, damage
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    pin = project.bind()
    record = project.record.read_bytes()
    selector = project.selector.read_bytes()
    if damage == "history-mode":
        project.history.chmod(0o775)
        expected = "Expected private project state."
    else:
        target = pin / "orchestration/fleet.yml"
        target.chmod(0o600)
        target.write_text("damaged: true\n")
        expected = "Modified configuration history preserved at"
    pin_tree = _local_state(pin)
    for action in (project.selected, project.current, project.bind):
        with pytest.raises(SelectionError, match=expected) as raised:
            action()
        if damage == "modified-content":
            assert str(pin) in str(raised.value)
            assert "move it aside" in str(raised.value)
        else:
            assert "move it aside" not in str(raised.value)
    if damage == "history-mode":
        assert stat.S_IMODE(project.history.lstat().st_mode) == 0o775
    else:
        assert _local_state(pin) == pin_tree
    assert project.record.read_bytes() == record
    assert project.selector.read_bytes() == selector


def test_separate_projects_and_selective_sharing(projects, tmp_path):
    a, b = projects
    shared = tmp_path / "common.yml"
    shutil.copyfile(_fleet(a), shared)
    (a / "host.yml").write_text("routes: {}\n")
    x, y = Project(a), Project(b)
    initial = x.bind(shared=shared)
    other = y.bind()
    assert initial != other and x.identity != y.identity and not (initial / "host.yml").exists()
    shared.write_bytes(shared.read_bytes() + b"\n# approved revision\n")
    changed = x.current()
    assert changed != initial and _fleet(changed).read_bytes() == shared.read_bytes()
    assert x.retained(initial.name) == initial
    assert y.current() == other and _fleet(initial).read_bytes() == _fleet(other).read_bytes()
    shared.unlink()
    with pytest.raises(OSError):
        x.current()
    assert Path(x.selector.read_text().strip()) == changed and y.current() == other
    assert not shared.exists()


def _legacy_goal_pin(project, config, *, nested=True, words=10000):
    """Reproduce a saved snapshot written before goals.yml left the digest."""
    extra = config / "orchestration/extra"
    if nested:
        extra.mkdir(parents=True)
        (extra / "goals.yml").write_text("schema_version: 1\n")
    pin = project.bind()
    if nested:
        (extra / "goals.yml").chmod(0o400)
    settings = config / "orchestration/goals.yml"
    settings.write_text(f"goal_body_word_limit: {words}\n")
    legacy_digest = project_module._digest(
        project_module._read_local(config, None, retained=True)
    )
    legacy = project.history / legacy_digest
    staging = project.history / "legacy-staging"
    shutil.copytree(pin, staging)
    (staging / "orchestration/goals.yml").write_text(
        f"goal_body_word_limit: {words}\n"
    )
    (staging / "orchestration/goals.yml").chmod(0o400)
    for entry in [staging, *staging.rglob("*")]:
        entry.chmod(0o700 if entry.is_dir() else 0o400)
    staging.rename(legacy)
    project.selector.write_text(f"{legacy}\n")
    for entry in [project.history, legacy, *legacy.rglob("*")]:
        entry.chmod(0o700 if entry.is_dir() else 0o400)
    project.selector.chmod(0o600)
    return pin, legacy, settings


def test_legacy_goal_snapshot_remains_valid_until_explicit_sync(tmp_path, monkeypatch):
    from kontor_fleet import __main__ as cli

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    before, legacy, settings = _legacy_goal_pin(project, config)
    assert legacy != before
    assert project.selected() == legacy
    assert project.retained(legacy.name) == legacy
    assert project.local_watch_origin(legacy, retained=False)
    assert cli._selection_changed(project, legacy) is False
    assert (legacy / "orchestration/goals.yml").exists()
    assert (legacy / "orchestration/extra/goals.yml").exists()

    # A nested goal file is still saved configuration and still counts as an edit.
    nested = config / "orchestration/extra/goals.yml"
    nested.chmod(0o600)
    nested.write_text("schema_version: 2\n")
    with pytest.raises(SelectionError, match="not the selected snapshot"):
        project.local_watch_origin(legacy, retained=False)
    assert cli._selection_changed(project, legacy) is True
    nested.write_text("schema_version: 1\n")
    nested.chmod(0o400)
    assert project.local_watch_origin(legacy, retained=False)

    # The old reader included the root goal preference; a change it would
    # report as an edit stays reported until the explicit sync.
    settings.write_text("goal_body_word_limit: 12000\n")
    with pytest.raises(SelectionError, match="not the selected snapshot"):
        project.local_watch_origin(legacy, retained=False)
    assert cli._selection_changed(project, legacy) is True
    settings.write_text("goal_body_word_limit: 10000\n")
    assert project.local_watch_origin(legacy, retained=False)

    synced = project.current(force=True)
    assert synced != legacy and synced.name != legacy.name
    assert not (synced / "orchestration/goals.yml").exists()
    assert (synced / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert (config / "orchestration/goals.yml").exists()
    assert project.retained(legacy.name) == legacy
    assert project.selected() == synced
    assert project.local_watch_origin(synced, retained=False)

    # After sync the live preference is outside the digest again.
    settings.write_text("goal_body_word_limit: 15000\n")
    assert project.local_watch_origin(synced, retained=False)
    assert cli._selection_changed(project, synced) is False
    nested.chmod(0o600)
    nested.write_text("schema_version: 3\n")
    with pytest.raises(SelectionError, match="not the selected snapshot"):
        project.local_watch_origin(synced, retained=False)
    assert cli._selection_changed(project, synced) is True
    nested.write_text("schema_version: 1\n")
    nested.chmod(0o400)
    assert project.local_watch_origin(synced, retained=False)


def _legacy_pending_world(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    settings = config / "orchestration/goals.yml"
    settings.write_text("goal_body_word_limit: 10000\n")
    extra = config / "orchestration/extra"
    extra.mkdir(parents=True)
    (extra / "goals.yml").write_text("schema_version: 1\n")
    project = Project(config)
    _interrupt_local_publication(project, monkeypatch)
    record = json.loads(project.record.read_text())
    modern = project.history / record["pending_snapshot"]
    legacy = project_module._digest(
        project_module._read_local(config, None, retained=True)
    )
    assert legacy != record["pending_snapshot"]
    _remove_local_pin(modern)
    record["pending_snapshot"] = legacy
    project_module.registration.write(project.record, record)
    return SimpleNamespace(
        root=root,
        state=state,
        config=config,
        project=project,
        record=record,
        digest=legacy,
        pin=project.history / legacy,
        settings=settings,
        extra=extra,
        changed=config / "orchestration/fleet.yml",
    )


@pytest.mark.parametrize("op", ["bind", "sync", "recover"])
def test_legacy_goal_pending_snapshot_recovers_unchanged_bytes(tmp_path, monkeypatch, op):
    world = _legacy_pending_world(tmp_path, monkeypatch)
    if op == "bind":
        result = world.project.bind()
    elif op == "sync":
        result = world.project.current(force=True)
    else:
        result = world.project.recover_pending()
    assert result == world.pin
    assert "pending_snapshot" not in json.loads(world.project.record.read_text())
    assert world.project.selected() == world.pin
    assert world.project.retained(world.digest) == world.pin
    assert (world.pin / "orchestration/goals.yml").read_text() == "goal_body_word_limit: 10000\n"
    assert (world.pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert_private_local_pin(world.pin)
    assert world.project.local_watch_origin(world.pin, retained=False)


@pytest.mark.parametrize("target", ["settings", "nested", "fleet"])
def test_legacy_goal_pending_snapshot_refuses_changed_bytes_without_writes(
    tmp_path, monkeypatch, target
):
    world = _legacy_pending_world(tmp_path, monkeypatch)
    changed = {
        "settings": world.settings,
        "nested": world.extra / "goals.yml",
        "fleet": world.changed,
    }[target]
    changed.write_bytes(changed.read_bytes() + b"\n# edited before recovery\n")
    before = _local_state(world.state)
    with pytest.raises(SelectionError, match="configuration changed before publication finished"):
        world.project.current(force=True)
    with pytest.raises(SelectionError, match="configuration changed before publication finished"):
        world.project.recover_pending()
    assert _local_state(world.state) == before
    assert "pending_snapshot" in json.loads(world.project.record.read_text())
    assert not os.path.lexists(world.pin)
    assert not os.path.lexists(world.project.selector)


def test_local_goal_preference_preserves_watch_origin(projects):
    a, _ = projects
    project = Project(a)
    pin = project.bind()
    origin = project.local_watch_origin(pin, retained=False)
    settings = a / "orchestration/goals.yml"
    for words in (10000, 15000):
        settings.write_text(f"goal_body_word_limit: {words}\n")
        assert project.local_watch_origin(pin, retained=False) == origin
        assert project.current() == pin
        assert not (pin / "orchestration/goals.yml").exists()
    settings.unlink()
    settings.symlink_to(_fleet(a))
    with pytest.raises(SelectionError, match="Linked configuration"):
        project.current()
    settings.unlink()
    _fleet(a).write_bytes(_fleet(a).read_bytes() + b"\n# changed policy\n")
    with pytest.raises(SelectionError, match="not the selected snapshot"):
        project.local_watch_origin(pin, retained=False)
    assert project.current() != pin
    (pin / "orchestration/goals.yml").write_text("goal_body_word_limit: 2\n")
    with pytest.raises(SelectionError, match="Modified configuration history"):
        project.retained(pin.name)


def test_shared_policy_follows_one_edit_in_both_projects(projects, tmp_path):
    x, y = map(Project, projects)
    shared = tmp_path / "fleet.yml"
    shutil.copyfile(_fleet(x.config), shared)
    before = [p.bind(shared=shared) for p in (x, y)]
    shared.write_bytes(shared.read_bytes() + b"# shared change\n")
    after = [p.current() for p in (x, y)]
    assert all(a != b for a, b in zip(before, after))
    assert x.report(after[0])["policy_hash"] == y.report(after[1])["policy_hash"]
    assert x.identity != y.identity
    assert all(p.retained(pin.name) == pin for p, pin in zip((x, y), before))


def test_bad_revision_does_not_advance_or_overwrite_previous_history(projects):
    a, _ = projects
    project = Project(a)
    old = project.bind()
    _fleet(a).write_text("schema_version: 2\ndomains: {}\n")
    with pytest.raises(SelectionError):
        project.current()
    assert Path(project.selector.read_text().strip()) == old
    assert project.retained(old.name) == old
    _fleet(old).chmod(0o600)
    _fleet(old).write_bytes(_fleet(old).read_bytes() + b"# changed\n")
    with pytest.raises(SelectionError):
        project.retained(old.name)


def test_copy_cannot_adopt_prior_authority_or_alter_other_selector(projects, tmp_path):
    a, b = projects
    x = Project(a)
    pin = x.bind()
    copied = shutil.copytree(a, tmp_path / "copy")
    with pytest.raises(SelectionError):
        Project(copied).bind()
    with pytest.raises(SelectionError):
        x.bind(shared=_fleet(b))
    assert x.current() == pin


def test_link_and_missing_mount_stay_missing(projects, tmp_path):
    a, b = projects
    x = Project(a)
    pin = x.bind()
    (a / "extra.yml").symlink_to(_fleet(b))
    with pytest.raises(SelectionError, match="Linked configuration entry."):
        x.current()
    assert x.selected() == pin
    a.rename(tmp_path / "removed")
    with pytest.raises(OSError):
        x.current()
    assert not a.exists()


def test_tracks_nested_configs_without_touching_checkout(projects, tmp_path):
    a, _ = projects
    upstream = tmp_path / "upstream"
    upstream.mkdir()
    config = shutil.copytree(a, upstream / "team" / "configs")
    git(upstream, "init", "-q", "-b", "master")
    git(upstream, "add", "team/configs")
    git(upstream, "commit", "-qm", "first")
    repo = tmp_path / "checkout"
    git(tmp_path, "clone", "-q", str(upstream), str(repo))
    root = repo / "team/configs"
    project = Project(root)
    first = project.bind(repo=repo)
    _fleet(root).write_bytes(_fleet(root).read_bytes() + b"# unpublished\n")
    assert project.current(force=True) == first
    _fleet(config).write_bytes(_fleet(config).read_bytes() + b"# approved\n")
    git(upstream, "commit", "-qam", "second")
    assert project.selected() == first
    latest = project.current(force=True)
    assert latest != first and _fleet(latest).read_bytes() == _fleet(config).read_bytes()
    assert project.selected() == latest
    assert project.retained(first.name) == first
    assert _fleet(root).read_bytes().endswith(b"# unpublished\n")
    assert project.report(latest)["source"] == "tracked"
    with pytest.raises(SelectionError):
        project.tracker().tree(repo, "HEAD")
    tracker = project.tracker()
    other = tmp_path / "other"
    git(tmp_path, "clone", "-q", str(upstream), str(other))
    record = tracker._root() / "follow.json"
    record.write_text(json.dumps(dict(json.loads(record.read_text()), repo=str(other))))
    with pytest.raises(SelectionError, match="drifted"):
        tracker.bound_profile(tracker._root())
    with pytest.raises(SelectionError, match="drifted"):
        project.current()


def test_cli_signals_held_tick(monkeypatch):
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", "/unused", "show"])
    monkeypatch.setattr(
        "kontor_fleet.__main__.run", lambda _: [{"status": "ok"}, {"status": "held"}]
    )
    assert main() == 1


def test_cli_scoped_override(projects, tmp_path, monkeypatch, capsys):
    a, b = projects
    flags = ["kontor_fleet", "--config-dir", str(a)]
    monkeypatch.setattr(sys, "argv", flags + ["bind"])
    assert main() == 0
    selected = json.loads(capsys.readouterr().out)
    monkeypatch.setattr(sys, "argv", flags + ["show", "--worktree", str(b)])
    assert main() != 0
    assert json.loads(capsys.readouterr().out)["status"] == "held"
    own = shutil.copytree(a, tmp_path / "other-tree")
    monkeypatch.setattr(sys, "argv", flags + ["show", "--worktree", str(own)])
    assert main() == 0
    assert json.loads(capsys.readouterr().out)["source"] == "worktree"
    assert Project(a).current().name == selected["snapshot"]


def test_failed_initial_selection_can_correct_branch(projects, tmp_path):
    a, _ = projects
    upstream = a.parent
    git(upstream, "init", "-q", "-b", "main")
    git(upstream, "add", "configs")
    git(upstream, "commit", "-qm", "initial")
    repo = tmp_path / "repo"
    git(tmp_path, "clone", "-q", str(upstream), str(repo))
    project = Project(repo / "configs")
    with pytest.raises(SelectionError):
        project.bind(repo=repo)
    assert not project.selector.exists() and not project.record.exists()
    pin = project.bind(repo=repo, branch="main")
    with pytest.raises(SelectionError):
        project.bind(repo=repo)
    assert project.current() == pin


def test_rebinding_with_lost_pointer_keeps_original_registration(projects, tmp_path):
    shared = tmp_path / "common.yml"
    shutil.copyfile(_fleet(projects[0]), shared)
    project = Project(projects[0])
    project.bind(shared=shared)
    original = project.record.read_bytes()
    project.selector.unlink()
    shared.write_text("invalid: true")
    with pytest.raises(SelectionError):
        project.bind(shared=shared)
    assert project.record.read_bytes() == original
    with pytest.raises(SelectionError):
        project.bind()


def test_observe_reads_recorded_selector_without_sync_or_bootstrap(projects, monkeypatch, capsys):
    from kontor_fleet import dispatch

    config = projects[0]
    project = Project(config)
    observed = []

    def inspect(pin, *args, **kwargs):
        assert kwargs["observe"] and not kwargs["supervise"]
        observed.append(pin)
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", inspect)
    flags = [
        "kontor_fleet", "--config-dir", str(config), "dispatch", "--observe",
        "--binding-key", "team/a/b", "--assignment", "task", "--placement", "place",
    ]
    monkeypatch.setattr(sys, "argv", flags)
    assert main() == 0 and not project.state.exists()
    override = json.loads(capsys.readouterr().out)
    assert override["config_dir"] == str(config) and override["snapshot"] == config.name
    assert observed == [config]
    observed.clear()
    pin = project.bind()
    _fleet(config).write_bytes(_fleet(config).read_bytes() + b"# not yet selected\n")
    assert main() == 0 and json.loads(capsys.readouterr().out)["snapshot"] == pin.name
    assert observed == [pin] and list(project.history.iterdir()) == [pin]
    assert project.selector.read_text().strip() == str(pin)

    project.selector.unlink()
    assert main() == 1 and not project.selector.exists()
    capsys.readouterr()
    project.selector.write_text(str(pin.parent / ".." / "history" / pin.name))
    project.selector.chmod(0o600)
    assert main() == 1
    capsys.readouterr()
    target = project.state / "other"
    project.selector.rename(target)
    target.write_text(str(pin))
    project.selector.symlink_to(target)
    assert main() == 1 and observed == [pin]
    assert list(project.history.iterdir()) == [pin]


def test_observe_without_default_state_root_does_not_create_it(projects, tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.delenv("XDG_STATE_HOME", raising=False)
    monkeypatch.setattr(sys, "argv", [
        "kontor_fleet", "--config-dir", str(projects[0]), "dispatch", "--observe",
        "--binding-key", "team/a/b", "--assignment", "task", "--placement", "place",
    ])
    assert main() == 1 and not (home / ".local").exists()


def test_historical_snapshot_is_for_observation_only(projects, monkeypatch, capsys):
    import kontor_fleet.dispatch as dispatch

    a, _ = projects
    project = Project(a)
    first = project.bind()
    _fleet(a).write_bytes(_fleet(a).read_bytes() + b"# revision\n")
    current = project.current()

    def read(pin, *args, **kwargs):
        assert kwargs["observe"] and not kwargs["supervise"] and pin == first
        return {"status": "reply_observed"}

    monkeypatch.setattr(dispatch, "dispatch", read)
    flags = [
        "kontor_fleet",
        "--config-dir",
        str(a),
        "dispatch",
        "--binding-key",
        "team/a/b",
        "--assignment",
        "task",
        "--placement",
        "place",
        "--pin",
        first.name,
    ]
    monkeypatch.setattr(sys, "argv", flags)
    assert main() != 0
    assert json.loads(capsys.readouterr().out)["status"] == "held"
    monkeypatch.setattr(sys, "argv", flags + ["--observe"])
    assert main() == 0
    assert json.loads(capsys.readouterr().out)["snapshot"] == first.name
    assert project.current() == current


@pytest.fixture
def labeled(monkeypatch, tmp_path):
    """Use the standalone entry point and real ledger with a simulated native seat."""
    import test_fleet_dispatch as delivery
    from kontor_fleet import __main__ as cli

    client = delivery.Dispatch()
    client.setUp()
    try:
        client.reject = False
        client.config = client.root / "orchestration/tooling.yml"
        client.config.write_text(
            client.config.read_text() + f"  watch_bindings: [{delivery.BINDING}]\n"
        )
        (client.root / "orchestration/fleet.yml").write_text(
            "schema_version: 2\n"
            "domains: {local: {provider: example, accounts: [one]}}\n"
            "models: {m: {domain: local, id: a/b, vendor: example, efforts: [high]}}\n"
            "chains: {c: [[m@high]]}\n"
            "bindings: {team/example/make: c}\n"
        )
        state = tmp_path / "state"
        state.mkdir(mode=0o700)
        monkeypatch.setenv("XDG_STATE_HOME", str(state))
        project = Project(client.root)
        project.bind()
        client.grant = delivery.DIGEST
        client.project = project.identity
        original_resolve = client.resolve

        def resolve(path, host, binding, **kwargs):
            result = original_resolve(path, host, binding, **kwargs)
            result["policy_hash"] = hashlib.sha256(
                (Path(path) / "orchestration/fleet.yml").read_bytes()
            ).hexdigest()
            return result

        monkeypatch.setattr(delivery.d.direct, "resolve_direct", resolve)
        monkeypatch.setattr(cli.watcher, "check_handoff", lambda *_: None)
        def register(worker, pin, binding, host):
            assert host == client.host
            return client.grant

        monkeypatch.setattr(cli.watcher.Watcher, "registration", register)
        client.enrollment = True
        monkeypatch.setattr(
            delivery.d.continuation,
            "enroll",
            lambda *_: {"attempts": []} if client.enrollment else None,
        )

        def run(label="example", observe=False):
            flags = [
                "--config-dir",
                str(client.root),
                "dispatch",
                "--binding-key",
                delivery.BINDING,
                "--assignment",
                str(client.assignment),
                "--placement",
                str(client.place),
                "--host-file",
                str(client.host),
                "--excluded-vendor",
                "excluded",
            ]
            if label is not None:
                flags += ["--label", label]
            if observe:
                flags += ["--observe"]
            return cli.run(cli._commands().parse_args(flags))

        client.run_cli = run
        yield client
    finally:
        # Undo the fixture and test patches before restoring the outer unittest mocks.
        monkeypatch.undo()
        client.doCleanups()


@pytest.mark.parametrize("case", ["binding", "missing", "parent"])
def test_label_requires_authority_before_placement(labeled, monkeypatch, case):
    from kontor_fleet import supervision

    if case == "binding":
        labeled.config.write_text(labeled.config.read_text().split("  watch_bindings:")[0])
    elif case == "missing":
        labeled.grant = None
    else:
        from kontor_fleet import dispatch

        monkeypatch.setenv("PASEO_AGENT_ID", "parent")
        monkeypatch.setattr(dispatch, "_PARENT_IDENTITY_SECONDS", 0)

        def unavailable(_):
            raise ValueError("Cannot verify parent")

        monkeypatch.setattr(supervision, "parent_identity", unavailable)
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert not labeled.agents and not labeled.sends


def test_label_requires_enrollment_and_original_grant_on_retry(labeled):
    from kontor_fleet import watcher

    labeled.enrollment = False
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert len(labeled.agents) == 1 and not labeled.sends
    assert not watcher.pending(labeled.project)
    labeled.enrollment = True
    original = labeled.grant
    labeled.grant = "a" * 64
    with pytest.raises(ValueError):
        labeled.run_cli()
    with pytest.raises(ValueError):
        labeled.run_cli(label=None)
    assert not labeled.sends
    labeled.grant = original
    assert labeled.run_cli()["status"] == "accepted"
    assert watcher.pending(labeled.project)
    assert labeled.run_cli()["status"] == "accepted"
    labeled.grant = "b" * 64
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert labeled.run_cli(observe=True)["status"] == "accepted"
    assert len(labeled.agents) == len(labeled.sends) == 1


def test_unlabeled_foreground_does_not_acquire_a_later_grant(labeled):
    from kontor_fleet import watcher

    assert labeled.run_cli(label=None)["status"] == "accepted"
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert not watcher.pending(labeled.project)
    assert len(labeled.agents) == len(labeled.sends) == 1


def test_label_holds_if_watch_disappears_after_reservation(labeled, monkeypatch):
    from kontor_fleet import dispatch, supervision

    save = dispatch._save

    def withdraw(project, goal, state, phase, **kwargs):
        save(project, goal, state, phase, **kwargs)
        if phase == "sending":
            supervision.retire(project, goal)

    monkeypatch.setattr(dispatch, "_save", withdraw)
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert not labeled.sends
    assert labeled.run_cli(observe=True)["status"] == "uncertain"


def test_label_rechecks_registration_after_handoff(labeled, monkeypatch):
    from kontor_fleet import dispatch, supervision, watcher

    def retire(*_):
        goal = "test-1"
        if dispatch._read_state(labeled.project, goal).get("phase") == "sending":
            supervision.retire(labeled.project, goal)

    monkeypatch.setattr(watcher, "check_handoff", retire)
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert not labeled.sends
    assert not watcher.pending(labeled.project)


@pytest.mark.parametrize("stage", ["handoff", "inspect"])
def test_withdrawn_grant_stops_the_next_effect(labeled, monkeypatch, stage):
    from kontor_fleet import dispatch, watcher

    inspect = dispatch._inspect

    def revoke(*_):
        labeled.grant = None

    def check(*args):
        result = inspect(*args)
        if dispatch._read_state(labeled.project, "test-1")["phase"] == "sending":
            revoke()
        return result

    if stage == "inspect":
        monkeypatch.setattr(dispatch, "_inspect", check)
    else:
        monkeypatch.setattr(watcher, "check_handoff", revoke)
    with pytest.raises(ValueError, match="authorization changed"):
        labeled.run_cli()
    assert len(labeled.agents) == int(stage == "inspect")
    assert not labeled.sends


def test_active_enrollment_loss_is_reported_without_resending(labeled):
    from kontor_fleet import supervision

    assert labeled.run_cli()["status"] == "accepted"
    supervision.retire(labeled.project, "test-1")
    with pytest.raises(ValueError, match="registration changed"):
        labeled.run_cli()
    assert labeled.run_cli(observe=True)["status"] == "accepted"
    assert len(labeled.agents) == len(labeled.sends) == 1


def test_labeled_resume_preserves_watch_for_unconfirmed_reply(labeled):
    from kontor_fleet import supervision, watcher

    assert labeled.run_cli()["status"] == "accepted"
    results = supervision.sweep(
        labeled.root,
        lambda *_: None,
        lambda: None,
        watch_grant=lambda *_: labeled.grant,
    )
    assert [row["status"] for row in results] == ["accepted"]
    labeled.agents[-1]["rows"].append(dict(type="assistant_message", text="done"))
    # This fixture has no enrolled native session or terminal message ID.
    assert labeled.run_cli()["status"] == "history_unconfirmed"
    assert watcher.pending(labeled.project)
    assert labeled.run_cli()["status"] == "history_unconfirmed"
    assert len(labeled.agents) == len(labeled.sends) == 1


def test_required_watch_scope_rejects_a_reader_without_the_marker(labeled, monkeypatch):
    from kontor_fleet import dispatch

    labeled.enrollment = False
    with pytest.raises(ValueError):
        labeled.run_cli()
    assert labeled.run_cli(observe=True)["status"] == "ready"
    read = dispatch._read_state

    def without_marker(*args):
        state = read(*args)
        assert state.pop("watch_required") is True
        return state

    monkeypatch.setattr(dispatch, "_read_state", without_marker)
    with pytest.raises(ValueError, match="original assignment"):
        labeled.run_cli(observe=True)
    assert len(labeled.agents) == 1 and not labeled.sends

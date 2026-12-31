"""Standalone operation, independent project roots and immutable recovery inputs."""

from pathlib import Path
import contextlib
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workflow/skills/epic-orchestration/scripts"))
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
        info = path.lstat()
        if path.is_symlink():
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
    x.bind()
    (a / "extra.yml").symlink_to(_fleet(b))
    with pytest.raises(SelectionError):
        x.current()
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

"""Recover a missing or damaged tracked release without losing enrollment settings."""

from __future__ import annotations

import io
import json
import os
import shutil
import stat
import subprocess
import sys
import threading
import unicodedata
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import tracking  # noqa: E402
from kontor_fleet.__main__ import main  # noqa: E402
from kontor_fleet.project import Project, SelectionError  # noqa: E402
from kontor_fleet.release import FILES  # noqa: E402


def git(path: Path, *args: str) -> str:
    env = dict(
        os.environ,
        GIT_AUTHOR_NAME="Test",
        GIT_AUTHOR_EMAIL="test@example.invalid",
        GIT_COMMITTER_NAME="Test",
        GIT_COMMITTER_EMAIL="test@example.invalid",
    )
    return subprocess.check_output(
        ["git", "-C", str(path), "-c", "commit.gpgsign=false", *args],
        text=True,
        env=env,
    ).strip()


def configure(folder: Path, key: str = "ONE") -> Path:
    orchestration = folder / "orchestration"
    orchestration.mkdir(parents=True)
    (orchestration / "orchestration.yml").write_text(
        yaml.safe_dump(
            {
                "schema_version": 1,
                "fleet": "orchestration/fleet.yml",
                "core_team": "orchestration/teams/core-team.yml",
                "project": {
                    "key": key,
                    "fleet": "orchestration/fleet.yml",
                    "resource_roots": {"project": "org/" + key},
                },
            }
        )
    )
    shutil.copyfile(
        ROOT / "config/examples/orchestration/fleet.yml",
        orchestration / "fleet.yml",
    )
    for name in FILES:
        path = orchestration / name
        if not path.exists():
            path.write_text("version: 1\n")
    return folder


def wipe(path: Path) -> None:
    for entry in [path, *path.rglob("*")]:
        if not entry.is_symlink():
            entry.chmod(0o700 if entry.is_dir() else 0o600)
    shutil.rmtree(path)


def _state_alias(root: Path, variant: str) -> tuple[Path, Path]:
    if variant in {"composed", "decomposed"}:
        stored = unicodedata.normalize(
            "NFD" if variant == "composed" else "NFC", "State-é"
        )
        normal = root / stored
        normal.mkdir()
        typed = unicodedata.normalize(
            "NFC" if variant == "composed" else "NFD", "State-é"
        )
        alias = root / typed
    else:
        normal = root / "State"
        normal.mkdir()
        if variant == "case":
            alias = root / "STATE"
        elif variant == "volume":
            alias = Path("/System/Volumes/Data") / normal.relative_to("/")
        else:
            alias = normal
    if alias != normal and (not alias.exists() or not alias.samefile(normal)):
        pytest.skip(f"filesystem does not expose the {variant} state alias")
    return normal, alias


def _enrollment(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    settings: str | None = None,
    *,
    branch: str = "release",
    config_path: str = "cfg/fleet",
) -> dict:
    top = tmp_path.resolve()
    state = top / "State"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    origin = top / "origin.git"
    origin.mkdir()
    git(origin, "init", "--quiet", "--bare", f"--initial-branch={branch}")
    repo = top / "repo"
    git(top, "clone", "--quiet", str(origin), str(repo))
    git(repo, "checkout", "--quiet", "-B", branch)
    config = configure(repo / config_path)
    git(repo, "add", config_path)
    git(repo, "commit", "--quiet", "-m", "seed")
    git(repo, "push", "--quiet", "origin", f"HEAD:{branch}")
    project = Project(config)
    pin = project.bind(repo=repo, branch=branch)
    consumer = replica = None
    if settings:
        consumer = configure(top / "consumer")
        replicas = {"consumer": str(consumer)}
        if settings in {"targets", "realm"}:
            replica = configure(top / "replica")
            replicas["targets"] = json.dumps([str(replica)])
        pin = project.tracker().follow(repo, config, **replicas)
        if settings == "realm":
            follow = project.state / "releases/follow.json"
            value = json.loads(follow.read_text())
            value.update(
                state_root=str(top / "realm-state"),
                kontor=str(top / "no-kontor"),
                realm_id="qa-realm",
            )
            follow.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")
            follow.chmod(0o600)
    return {
        "top": top,
        "state": state,
        "origin": origin,
        "repo": repo,
        "config": config,
        "project": project,
        "pin": pin,
        "consumer": consumer,
        "replica": replica,
        "branch": branch,
    }


def _follow_path(project: Project) -> Path:
    return project.state / "releases/follow.json"


def _snapshot(project: Project) -> dict:
    selector = project.selector
    return {
        "record": project.record.read_bytes(),
        "follow_bytes": _follow_path(project).read_bytes(),
        "follow": json.loads(_follow_path(project).read_text()),
        "selector": selector.read_text() if os.path.lexists(selector) else None,
        "selector_stat": selector.lstat() if os.path.lexists(selector) else None,
    }


def _assert_settings_preserved(
    before: dict,
    project: Project,
    *,
    revision_changed: bool = False,
    selector_changed: bool = False,
) -> None:
    after = _snapshot(project)
    assert after["record"] == before["record"]
    old_follow, new_follow = before["follow"], after["follow"]
    assert set(new_follow) == set(old_follow)
    changed = {
        key
        for key in old_follow
        if old_follow[key] != new_follow[key] and key != "checked"
    }
    expected = {"revision"} if revision_changed else set()
    assert changed == expected
    for key in ("consumer", "targets", "realm_id", "state_root", "kontor"):
        assert new_follow.get(key) == old_follow.get(key)
    if selector_changed:
        assert after["selector"] != before["selector"]
    else:
        assert after["selector"] == before["selector"]
        if before["selector_stat"] is not None:
            assert after["selector_stat"].st_ino == before["selector_stat"].st_ino
            assert after["selector_stat"].st_mtime_ns == before["selector_stat"].st_mtime_ns


def _exact(release: Path, repo: Path, tree: str | None = None) -> bool:
    if not release.is_dir():
        return False
    rows = [
        line.split(None, 3)
        for line in git(repo, "ls-tree", "-r", tree or release.name).splitlines()
    ]
    wanted = {name: sha for _, _, sha, name in rows}
    have = {
        p.relative_to(release).as_posix(): git(repo, "hash-object", str(p))
        for p in release.rglob("*")
        if p.is_file()
    }
    return wanted == have


def _run_cli(*argv: object) -> tuple[int, str, str]:
    out, err, previous = io.StringIO(), io.StringIO(), sys.argv
    sys.argv = ["kontor_fleet", *map(str, argv)]
    try:
        with redirect_stdout(out), redirect_stderr(err):
            try:
                code = main()
            except SystemExit as exc:
                code = exc.code
    finally:
        sys.argv = previous
    return code, out.getvalue(), err.getvalue()


def _damage(world: dict, how: str) -> Path:
    project, pin = world["project"], world["pin"]
    if how in {"missing", "missing-newer", "missing-offline"}:
        wipe(pin)
    elif how in {"modified", "moved-aside"}:
        fleet = pin / "orchestration/fleet.yml"
        fleet.chmod(0o600)
        fleet.write_text("damaged: true\n")
        if how == "moved-aside":
            pin.rename(world["top"] / "aside")
    if how == "missing-newer":
        fleet = world["config"] / "orchestration/fleet.yml"
        fleet.write_text(fleet.read_text() + "\n# newer\n")
        git(world["repo"], "commit", "--quiet", "-am", "newer")
        git(world["repo"], "push", "--quiet", "origin", f"HEAD:{world['branch']}")
    if how == "missing-offline":
        world["origin"].rename(world["top"] / "origin.gone")
    return project.selector


def _run_command(world: dict, name: str):
    config, repo, pin = world["config"], world["repo"], world["pin"]
    project = Project(config)
    if name == "sync":
        return _run_cli("--config-dir", config, "show", "--sync")
    if name == "repeat-bind":
        return _run_cli(
            "--config-dir",
            config,
            "bind",
            "--repository",
            repo,
            "--branch",
            world["branch"],
        )
    if name == "rebind":
        return _run_cli(
            "--config-dir",
            config,
            "bind",
            "--repository",
            repo,
            "--branch",
            world["branch"],
            "--rebind",
        )
    if name == "refresh":
        project.tracker().refresh(pin, force=True)
        return 0, "", ""
    if name == "current-force":
        project.current(force=True)
        return 0, "", ""
    if name == "current":
        project.current()
        return 0, "", ""
    if name == "consumer":
        project.tracker().consumer_fleet_dir(world["consumer"])
        return 0, "", ""
    raise AssertionError(name)


MATRIX = []
for _newer in (False, True):
    for _settings in (None, "targets", "realm"):
        for _cmd in (
            "sync",
            "repeat-bind",
            "rebind",
            "refresh",
            "current-force",
            "current",
        ):
            if _settings == "realm" and _cmd == "sync":
                continue
            MATRIX.append((_newer, _settings, _cmd))
        if _settings:
            MATRIX.append((_newer, _settings, "consumer"))


@pytest.mark.parametrize(
    ("newer", "settings", "command"),
    MATRIX,
    ids=[
        f"{'newer' if newer else 'original'}-{settings or 'plain'}-{command}"
        for newer, settings, command in MATRIX
    ],
)
def test_missing_tracked_release_recovers_without_losing_tracking_settings(
    tmp_path, monkeypatch, newer, settings, command
):
    world = _enrollment(tmp_path, monkeypatch, settings)
    project = world["project"]
    before = _snapshot(project)
    _damage(world, "missing-newer" if newer else "missing")
    code, out, err = _run_command(world, command)
    assert code == 0, (out, err)
    pin = world["pin"]
    selected = Path(_snapshot(project)["selector"].strip())
    assert _exact(selected, world["repo"])
    if newer:
        assert selected != pin and not pin.exists()
    else:
        assert selected == pin
    _assert_settings_preserved(
        before, project, revision_changed=newer, selector_changed=newer
    )


def test_sync_replica_and_consumer_repair_missing_release_and_keep_settings(
    tmp_path, monkeypatch
):
    world = _enrollment(tmp_path, monkeypatch, "targets")
    project = world["project"]
    before = _snapshot(project)
    _damage(world, "missing")
    code, out, err = _run_cli("--config-dir", world["config"], "show", "--sync")
    assert code == 0, (out, err)
    shown = json.loads(out)
    assert shown["snapshot"] == world["pin"].name
    assert _exact(world["pin"], world["repo"])
    assert _exact(world["replica"], world["repo"], world["pin"].name)
    _assert_settings_preserved(before, project)

    _damage(world, "missing")
    selected = project.tracker().consumer_fleet_dir(world["consumer"])
    assert selected == world["pin"] and _exact(selected, world["repo"])
    _assert_settings_preserved(before, project)


def test_modified_release_is_preserved_then_rebuilt_after_owner_moves_it_aside(
    tmp_path, monkeypatch
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    before = _snapshot(project)
    _damage(world, "modified")
    damaged = (pin / "orchestration/fleet.yml").read_bytes()
    with pytest.raises(SelectionError, match="modified upstream snapshot preserved"):
        project.current(force=True)
    assert (pin / "orchestration/fleet.yml").read_bytes() == damaged
    assert _snapshot(project)["selector"] == before["selector"]
    assert _snapshot(project)["follow"] == before["follow"]

    pin.rename(world["top"] / "aside")
    assert project.current(force=True) == pin
    assert _exact(pin, world["repo"])
    aside = world["top"] / "aside"
    assert (aside / "orchestration/fleet.yml").read_bytes() == damaged
    _assert_settings_preserved(before, project)


def test_offline_current_consumer_and_nonforced_refresh_rebuild_from_local_git(
    tmp_path, monkeypatch
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    before = _snapshot(project)
    _damage(world, "missing-offline")
    assert project.current() == pin
    assert _exact(pin, world["repo"])
    _assert_settings_preserved(before, project)
    _damage(world, "missing")
    assert project.tracker().consumer_fleet_dir(world["consumer"]) == pin
    assert _exact(pin, world["repo"])
    _assert_settings_preserved(before, project)

    follow = _follow_path(project)
    stale = json.loads(follow.read_text())
    stale["checked"] = "0"
    follow.write_text(json.dumps(stale, indent=2, sort_keys=True) + "\n")
    follow.chmod(0o600)
    before_stale = _snapshot(project)
    _damage(world, "missing")
    assert project.tracker().refresh(pin) == pin
    assert _exact(pin, world["repo"])
    _assert_settings_preserved(before_stale, project)
    assert (project.state / "releases/refresh-held.json").is_file()

    _damage(world, "missing")
    selector_before = _snapshot(project)["selector"]
    follow_before = follow.read_bytes()
    with pytest.raises(tracking.FetchError):
        project.tracker().refresh(pin, force=True)
    assert not pin.exists()
    assert _snapshot(project)["selector"] == selector_before
    assert follow.read_bytes() == follow_before


@pytest.mark.parametrize(
    "shape",
    [
        "selector-no-newline",
        "selector-extra-line",
        "selector-trailing-space",
        "selector-crlf",
        "selector-double-slash",
        "selector-relative",
        "selector-traversal",
        "selector-wrong-root",
        "selector-wrong-revision",
        "selector-symlink",
        "selector-dangling-link",
        "selector-permissions",
        "selector-hardlink",
        "selector-missing",
        "follow-missing",
        "follow-malformed",
        "follow-permissions",
        "follow-symlink",
        "follow-dangling-link",
        "follow-bad-targets",
        "follow-bad-origin",
        "follow-bad-checked",
        "root-symlink",
        "root-dangling-link",
        "root-file",
        "root-permissions",
        "release-symlink",
        "release-dangling-link",
        "release-file",
        "release-directory-permissions",
        "release-file-permissions",
        "release-inner-link",
        "origin-changed",
    ],
)
def test_refresh_rejects_unsafe_or_malformed_state_without_repairing_it(
    tmp_path, monkeypatch, shape
):
    world = _enrollment(tmp_path, monkeypatch)
    project, pin, top = world["project"], world["pin"], world["top"]
    selector, follow, root = project.selector, _follow_path(project), pin.parent
    _damage(world, "missing")
    selector_before = selector.read_bytes() if selector.is_file() else None
    follow_before = follow.read_bytes()
    if shape == "selector-no-newline":
        selector.write_bytes(str(pin).encode())
        selector.chmod(0o600)
    elif shape == "selector-extra-line":
        selector.write_bytes(f"{pin}\n# x\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-trailing-space":
        selector.write_bytes(f"{pin} \n".encode())
        selector.chmod(0o600)
    elif shape == "selector-crlf":
        selector.write_bytes(f"{pin}\r\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-double-slash":
        selector.write_bytes(f"{pin.parent}//{pin.name}\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-relative":
        selector.write_bytes(f"{pin.name}\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-traversal":
        selector.write_bytes(f"{pin.parent}/../releases/{pin.name}\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-wrong-root":
        other = top / "other" / "releases"
        other.mkdir(parents=True)
        (other / pin.name).mkdir()
        selector.write_bytes(f"{other / pin.name}\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-wrong-revision":
        selector.write_bytes(f"{pin.parent / 'not-a-revision'}\n".encode())
        selector.chmod(0o600)
    elif shape == "selector-symlink":
        target = top / "real-selector"
        target.write_bytes(selector_before)
        target.chmod(0o600)
        selector.unlink()
        selector.symlink_to(target)
    elif shape == "selector-dangling-link":
        target = top / "gone-selector"
        selector.unlink()
        selector.symlink_to(target)
    elif shape == "selector-permissions":
        selector.chmod(0o644)
    elif shape == "selector-hardlink":
        os.link(selector, top / "selector-hardlink")
    elif shape == "selector-missing":
        selector.unlink()
    elif shape == "follow-missing":
        follow.unlink()
    elif shape == "follow-malformed":
        follow.write_text("{")
        follow.chmod(0o600)
    elif shape == "follow-permissions":
        follow.chmod(0o644)
    elif shape == "follow-symlink":
        target = top / "real-follow.json"
        follow.rename(target)
        target.chmod(0o600)
        follow.symlink_to(target)
    elif shape == "follow-dangling-link":
        follow.unlink()
        follow.symlink_to(top / "gone-follow.json")
    elif shape == "follow-bad-targets":
        value = json.loads(follow.read_text())
        value["targets"] = "not-json"
        follow.write_text(json.dumps(value))
        follow.chmod(0o600)
    elif shape == "follow-bad-origin":
        value = json.loads(follow.read_text())
        value["origin"] = "0" * 64
        follow.write_text(json.dumps(value))
        follow.chmod(0o600)
    elif shape == "follow-bad-checked":
        value = json.loads(follow.read_text())
        value["checked"] = "not-a-time"
        follow.write_text(json.dumps(value))
        follow.chmod(0o600)
    elif shape == "root-symlink":
        root.rename(root.parent / "releases-store")
        root.symlink_to(root.parent / "releases-store", target_is_directory=True)
    elif shape == "root-dangling-link":
        root.rename(root.parent / "releases-store")
        root.symlink_to(top / "gone-releases", target_is_directory=True)
    elif shape == "root-file":
        root.rename(root.parent / "releases-store")
        root.write_text("not a directory\n")
    elif shape == "root-permissions":
        root.chmod(0o755)
    elif shape == "release-symlink":
        outside = top / "outside-release"
        outside.mkdir()
        (outside / "orchestration").mkdir()
        (outside / "orchestration/fleet.yml").write_text("version: 1\n")
        pin.symlink_to(outside, target_is_directory=True)
    elif shape == "release-dangling-link":
        pin.symlink_to(top / "gone-release", target_is_directory=True)
    elif shape == "release-file":
        pin.write_text("not a directory\n")
    elif shape == "release-directory-permissions":
        pin.mkdir()
        (pin / "orchestration").mkdir()
        (pin / "orchestration/fleet.yml").write_text("version: 1\n")
        pin.chmod(0o777)
    elif shape == "release-file-permissions":
        pin.mkdir()
        (pin / "orchestration").mkdir()
        data = pin / "orchestration/fleet.yml"
        data.write_text("version: 1\n")
        data.chmod(0o666)
    elif shape == "release-inner-link":
        pin.mkdir()
        (pin / "orchestration").mkdir()
        data = pin / "orchestration/fleet.yml"
        data.write_text("version: 1\n")
        (pin / "extra").symlink_to(top)
    elif shape == "origin-changed":
        git(world["repo"], "remote", "set-url", "origin", str(top / "other-origin.git"))

    selector_before = (
        selector.read_bytes() if selector.is_file() and not selector.is_symlink() else None
    )
    follow_before = follow.read_bytes() if follow.is_file() and not follow.is_symlink() else None
    root_stat = root.lstat() if root.exists() or root.is_symlink() else None
    if shape == "selector-wrong-revision":
        with pytest.raises(SelectionError, match="Invalid tracked selector"):
            project.current(force=True)
    else:
        with pytest.raises((SelectionError, OSError)):
            project.tracker().refresh(pin, force=True)
    if shape not in {
        "release-symlink",
        "release-directory-permissions",
        "release-file-permissions",
        "release-inner-link",
    }:
        assert not pin.is_dir()
    if shape == "selector-symlink":
        assert selector.is_symlink() and selector.resolve() == (top / "real-selector")
    elif shape == "selector-dangling-link":
        assert selector.is_symlink() and not selector.exists()
    elif shape == "selector-permissions":
        assert stat.S_IMODE(selector.stat().st_mode) == 0o644
    elif shape == "selector-missing":
        assert not os.path.lexists(selector)
    elif shape == "follow-missing":
        assert not os.path.lexists(follow) and selector.read_bytes() == selector_before
    elif shape == "follow-symlink":
        assert follow.is_symlink() and follow.resolve() == (top / "real-follow.json")
        assert selector.read_bytes() == selector_before
    elif shape == "follow-dangling-link":
        assert follow.is_symlink() and not follow.exists()
        assert selector.read_bytes() == selector_before
    else:
        if selector_before is not None:
            assert selector.read_bytes() == selector_before
        if follow_before is not None:
            assert follow.read_bytes() == follow_before
    if shape == "release-symlink":
        assert pin.is_symlink()
    elif shape == "release-dangling-link":
        assert pin.is_symlink() and not pin.exists()
    elif shape == "release-file":
        assert pin.is_file()
    elif shape == "release-directory-permissions":
        assert stat.S_IMODE(pin.lstat().st_mode) == 0o777
    elif shape == "release-file-permissions":
        assert stat.S_IMODE((pin / "orchestration/fleet.yml").lstat().st_mode) == 0o666
    elif shape == "release-inner-link":
        assert (pin / "extra").is_symlink()
    if shape in {"root-symlink", "root-dangling-link"}:
        assert root.is_symlink()
    if shape == "root-file":
        assert root.is_file()
    if shape == "root-permissions":
        assert stat.S_IMODE(root.lstat().st_mode) == 0o755
    if root_stat is not None and shape not in {
        "root-symlink",
        "root-dangling-link",
        "root-file",
    }:
        assert root.exists()


@pytest.mark.parametrize("kind", ["random", "sibling-tree"])
def test_refresh_rejects_well_formed_unrelated_revision_without_state_change(
    tmp_path, monkeypatch, kind
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    revision = git(
        world["repo"], "rev-parse", f"refs/remotes/origin/{world['branch']}"
    )
    unrelated = (
        "1" * 40
        if kind == "random"
        else git(world["repo"], "rev-parse", f"{revision}:cfg/fleet/orchestration")
    )
    if kind == "sibling-tree" and unrelated == pin.name:
        pytest.skip("synthetic tree matched enrolled tree")
    assert unrelated != pin.name
    _damage(world, "missing")
    before = _snapshot(project)
    unrelated_path = pin.parent / unrelated
    project.selector.write_bytes(f"{unrelated_path}\n".encode())
    project.selector.chmod(0o600)
    selector_before = project.selector.read_bytes()
    with pytest.raises(SelectionError, match="unproven upstream snapshot"):
        project.current(force=True)
    assert not pin.exists() and not unrelated_path.exists()
    assert project.selector.read_bytes() == selector_before
    assert _follow_path(project).read_bytes() == before["follow_bytes"]
    assert project.record.read_bytes() == before["record"]
    code, _, _ = _run_cli("--config-dir", world["config"], "show", "--sync")
    assert code != 0
    assert not pin.exists() and not unrelated_path.exists()
    assert project.selector.read_bytes() == selector_before
    assert _follow_path(project).read_bytes() == before["follow_bytes"]
    with pytest.raises(SelectionError, match="unproven upstream snapshot"):
        project.tracker().refresh(unrelated_path, force=True)
    assert not pin.exists() and not unrelated_path.exists()
    assert project.selector.read_bytes() == selector_before
    assert _follow_path(project).read_bytes() == before["follow_bytes"]


@pytest.mark.parametrize(
    "damage",
    [
        "root-link",
        "root-permissions",
        "root-replaced",
        "selector-link",
        "selector-dangling-link",
    ],
)
def test_refresh_rechecks_root_and_selector_links_under_lock(
    tmp_path, monkeypatch, damage
):
    world = _enrollment(tmp_path, monkeypatch)
    project, pin = world["project"], world["pin"]
    tracker = project.tracker()
    before = _snapshot(project)
    prechecked = threading.Event()
    original = tracking.Tracker._check_root

    def observed(self, root):
        original(self, root)
        prechecked.set()

    monkeypatch.setattr(tracking.Tracker, "_check_root", observed)
    if damage == "selector-link":
        replacement = project.state / "other-selector"
        replacement.write_bytes(project.selector.read_bytes())
        replacement.chmod(0o600)
    outcome = []

    def refresh():
        try:
            outcome.append(tracker.refresh(pin, force=True))
        except Exception as exc:  # noqa: BLE001 - captured for the assertion below
            outcome.append(exc)

    with tracking.selection_lock(tracker.selector):
        thread = threading.Thread(target=refresh)
        thread.start()
        assert prechecked.wait(5)
        if damage == "root-link":
            root = pin.parent
            root.rename(root.parent / "releases-store")
            root.symlink_to(root.parent / "releases-store", target_is_directory=True)
        elif damage == "root-permissions":
            pin.parent.chmod(0o755)
        elif damage == "root-replaced":
            root = pin.parent
            shutil.copytree(root, root.parent / "releases-copy")
            root.rename(root.parent / "releases-store")
            (root.parent / "releases-copy").rename(root)
        elif damage == "selector-link":
            project.selector.unlink()
            project.selector.symlink_to(project.state / "other-selector")
        else:
            project.selector.unlink()
            project.selector.symlink_to(project.state / "gone-selector")
    thread.join(5)
    assert not thread.is_alive()
    assert len(outcome) == 1 and isinstance(outcome[0], SelectionError), outcome
    if damage == "root-link":
        assert pin.parent.is_symlink()
    elif damage == "root-permissions":
        assert stat.S_IMODE(pin.parent.lstat().st_mode) == 0o755
    elif damage == "root-replaced":
        assert (pin.parent.parent / "releases-store" / pin.name).is_dir()
    elif damage == "selector-link":
        assert project.selector.is_symlink()
        assert (project.state / "other-selector").read_bytes() == before["selector"].encode()
    else:
        assert project.selector.is_symlink() and not project.selector.exists()
    assert _follow_path(project).read_bytes() == before["follow_bytes"]
    assert project.record.read_bytes() == before["record"]


@pytest.mark.parametrize("subject", ["directory", "file"])
def test_damaged_release_permissions_are_refused_without_modification(
    tmp_path, monkeypatch, subject
):
    world = _enrollment(tmp_path, monkeypatch)
    project, pin = world["project"], world["pin"]
    before = _snapshot(project)
    if subject == "directory":
        pin.chmod(0o777)
        expected = stat.S_IMODE(pin.lstat().st_mode)
    else:
        data = pin / "orchestration/fleet.yml"
        data.chmod(0o666)
        expected = stat.S_IMODE(data.lstat().st_mode)
    with pytest.raises(SelectionError):
        project.tracker().refresh(pin, force=True)
    if subject == "directory":
        assert stat.S_IMODE(pin.lstat().st_mode) == expected == 0o777
    else:
        assert stat.S_IMODE((pin / "orchestration/fleet.yml").lstat().st_mode) == expected == 0o666
    assert project.selector.read_text() == before["selector"]
    assert _follow_path(project).read_bytes() == before["follow_bytes"]


def test_newer_upstream_dangling_release_link_is_preserved(tmp_path, monkeypatch):
    world = _enrollment(tmp_path, monkeypatch)
    project, pin = world["project"], world["pin"]
    before = _snapshot(project)
    _damage(world, "missing-newer")
    new_tree = git(world["repo"], "rev-parse", f"HEAD:{'cfg/fleet'}")
    assert new_tree != pin.name
    new_release = pin.parent / new_tree
    new_release.symlink_to(world["top"] / "gone-release", target_is_directory=True)
    with pytest.raises(SelectionError):
        project.current(force=True)
    assert new_release.is_symlink() and not new_release.exists()
    assert not pin.exists()
    assert project.selector.read_text() == before["selector"]
    assert _follow_path(project).read_bytes() == before["follow_bytes"]
    assert project.record.read_bytes() == before["record"]


def test_unchanged_selector_detection_requires_existing_final_target(tmp_path):
    state = tmp_path.resolve() / "state"
    state.mkdir()
    selector = state / "selected"
    missing = state / "releases" / ("a" * 40)
    selector.write_bytes(f"{missing}\n".encode())
    selector.chmod(0o600)
    before = selector.lstat()
    calls = []
    real_fsync = os.fsync

    def spy_fsync(fd):
        calls.append(stat.S_ISREG(os.fstat(fd).st_mode))
        return real_fsync(fd)

    from kontor_fleet import tracking as subject

    original = os.fsync
    os.fsync = spy_fsync
    try:
        subject.write_selection(selector, missing)
    finally:
        os.fsync = original
    after = selector.lstat()
    assert (after.st_ino, after.st_mtime_ns) != (before.st_ino, before.st_mtime_ns)
    assert selector.read_bytes() == f"{missing}\n".encode()
    assert calls == ([True, False] if os.name == "posix" else [True])


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
def test_missing_release_recovers_with_mixed_state_root_spelling(
    tmp_path, monkeypatch, variant
):
    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    if alias == normal:
        pytest.skip(f"filesystem does not expose the {variant} alias")
    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    top = root
    origin = top / "origin.git"
    origin.mkdir()
    git(origin, "init", "--quiet", "--bare", "--initial-branch=release")
    repo = top / "repo"
    git(top, "clone", "--quiet", str(origin), str(repo))
    git(repo, "checkout", "--quiet", "-B", "release")
    config = configure(repo / "cfg/fleet")
    git(repo, "add", "cfg")
    git(repo, "commit", "--quiet", "-m", "seed")
    git(repo, "push", "--quiet", "origin", "HEAD:release")
    project = Project(config)
    pin = project.bind(repo=repo, branch="release")
    alias_pin = alias / pin.relative_to(normal)
    if not alias_pin.samefile(pin):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    project.selector.write_bytes(f"{alias_pin}\n".encode())
    project.selector.chmod(0o600)
    selector_before = project.selector.read_bytes()
    follow_before = _follow_path(project).read_bytes()
    wipe(pin)
    assert Project(config).current() == pin
    assert _exact(pin, repo)
    assert project.selector.read_bytes() == selector_before
    assert _follow_path(project).read_bytes() == follow_before
    monkeypatch.setenv("XDG_STATE_HOME", str(alias))
    aliased = Project(config)
    assert aliased.selector.samefile(project.selector)
    assert aliased.selected().samefile(pin)


def test_tracked_read_only_inspection_and_unchanged_refresh_do_not_write(
    tmp_path, monkeypatch
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    before = _snapshot(project)
    project.state.chmod(0o500)
    pin.parent.chmod(0o500)
    try:
        assert project.selected() == pin
        assert project.current() == pin
        code, out, err = _run_cli("--config-dir", world["config"], "show")
        assert code == 0, (out, err)
        assert json.loads(out)["snapshot"] == pin.name
    finally:
        project.state.chmod(0o700)
        pin.parent.chmod(0o700)
    _assert_settings_preserved(before, project)


@pytest.mark.parametrize("shape", ["missing", "dangling-link", "symlink"])
def test_bind_and_rebind_refuse_missing_or_linked_selector_without_reset(
    tmp_path, monkeypatch, shape
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    _damage(world, "missing")
    before = _snapshot(project)
    if shape == "missing":
        project.selector.unlink()
    elif shape == "dangling-link":
        project.selector.unlink()
        project.selector.symlink_to(project.state / "gone-selector")
    else:
        target = project.state / "selector-target"
        project.selector.rename(target)
        target.chmod(0o600)
        project.selector.symlink_to(target)
    for rebind in (False, True):
        with pytest.raises(SelectionError):
            project.bind(repo=world["repo"], branch=world["branch"], rebind=rebind)
        assert project.record.read_bytes() == before["record"]
        assert _follow_path(project).read_bytes() == before["follow_bytes"]
        if shape == "missing":
            assert not os.path.lexists(project.selector)
        else:
            assert project.selector.is_symlink()
        assert not pin.exists()


def test_override_folders_never_repair_or_modify_live_tracked_state(
    tmp_path, monkeypatch
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    before = _snapshot(project)
    _damage(world, "missing")
    override = configure(world["top"] / "override")
    override_before = {
        str(p.relative_to(override)): p.read_bytes()
        for p in override.rglob("*")
        if p.is_file()
    }
    code, out, err = _run_cli("--config-dir", override, "show", "--sync")
    assert code == 0, (out, err)
    assert json.loads(out)["source"] == "override"
    assert project.tracker().refresh(override) == override
    assert not pin.exists()
    assert _snapshot(project)["selector"] == before["selector"]
    assert _follow_path(project).read_bytes() == before["follow_bytes"]
    assert project.record.read_bytes() == before["record"]
    after_override = {
        str(p.relative_to(override)): p.read_bytes()
        for p in override.rglob("*")
        if p.is_file()
    }
    assert after_override == override_before


@pytest.mark.parametrize("fault", ["snapshot-rename", "directory-flush", "follow-save", "selector-replace"])
def test_missing_release_fault_recovery_finishes_without_loss(
    tmp_path, monkeypatch, fault
):
    world = _enrollment(tmp_path, monkeypatch, "realm")
    project, pin = world["project"], world["pin"]
    if fault in {"snapshot-rename", "directory-flush"}:
        _damage(world, "missing")
    elif fault in {"follow-save", "selector-replace"}:
        _damage(world, "missing-newer")
    else:
        raise AssertionError(fault)
    before = _snapshot(project)
    real_rename, real_fsync, real_save, real_write = (
        Path.rename,
        os.fsync,
        tracking._save,
        tracking.write_selection,
    )
    fired = False

    if fault == "snapshot-rename":
        def fail_rename(self, target):
            nonlocal fired
            if not fired and Path(target).name == pin.name:
                fired = True
                raise OSError("injected snapshot rename failure")
            return real_rename(self, target)

        monkeypatch.setattr(Path, "rename", fail_rename)

        def command():
            return project.current(force=False)
    elif fault == "directory-flush":
        def fail_fsync(fd):
            nonlocal fired
            if not fired and stat.S_ISDIR(os.fstat(fd).st_mode):
                fired = True
                raise OSError("injected directory flush failure")
            return real_fsync(fd)

        monkeypatch.setattr(tracking.os, "fsync", fail_fsync)

        def command():
            return project.current(force=False)
    elif fault == "follow-save":
        def fail_save(path, value):
            nonlocal fired
            if not fired and Path(path).name == "follow.json":
                fired = True
                raise OSError("injected follow save failure")
            return real_save(path, value)

        monkeypatch.setattr(tracking, "_save", fail_save)

        def command():
            return project.current(force=True)
    else:
        def fail_write(target, path):
            nonlocal fired
            if not fired:
                fired = True
                raise OSError("injected selector replacement failure")
            return real_write(target, path)

        monkeypatch.setattr(tracking, "write_selection", fail_write)

        def command():
            return project.current(force=True)

    with pytest.raises((OSError, SelectionError)):
        command()
    assert fired
    if fault == "snapshot-rename":
        assert not pin.exists()
        assert project.selector.read_bytes() == before["selector"].encode()
        assert _follow_path(project).read_bytes() == before["follow_bytes"]
        assert project.current(force=False) == pin
        _assert_settings_preserved(before, project)
    elif fault == "directory-flush":
        assert pin.is_dir()
        assert project.selector.read_bytes() == before["selector"].encode()
        assert _follow_path(project).read_bytes() == before["follow_bytes"]
        assert project.current(force=False) == pin
        _assert_settings_preserved(before, project)
    elif fault == "follow-save":
        assert not pin.exists()
        assert project.selector.read_bytes() == before["selector"].encode()
        assert _follow_path(project).read_bytes() == before["follow_bytes"]
        assert project.current(force=True) != pin
        _assert_settings_preserved(
            before, project, revision_changed=True, selector_changed=True
        )
    else:
        assert _follow_path(project).read_bytes() != before["follow_bytes"]
        assert project.selector.read_bytes() == before["selector"].encode()
        assert not pin.exists()
        assert project.current(force=True) != pin
        _assert_settings_preserved(
            before, project, revision_changed=True, selector_changed=True
        )
    assert _exact(Path(project.selector.read_text().strip()), world["repo"])

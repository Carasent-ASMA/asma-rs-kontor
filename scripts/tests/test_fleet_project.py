"""Standalone operation, independent project roots and immutable recovery inputs."""

from pathlib import Path
import json
import shutil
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
    latest = project.current(force=True)
    assert latest != first and _fleet(latest).read_bytes() == _fleet(config).read_bytes()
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

"""A registered project keeps its exact evidence when macOS spells the state root differently."""

import hashlib
import shutil
from pathlib import Path

import pytest

from test_fleet_project import Project, SelectionError, configure
from kontor_fleet import architect, delivery, direct, guidance, lifecycle, standalone


@pytest.fixture(params=["normal", "case", "data", "mount"])
def history(request, tmp_path, monkeypatch):
    base = tmp_path.resolve()
    root = base / "State"
    root.mkdir()
    mount = base / "mount"
    mount.symlink_to(root)
    spelling = {
        "normal": root,
        "case": base / "STATE",
        "data": Path("/System/Volumes/Data") / root.relative_to("/"),
        "mount": mount,
    }[request.param]
    if not spelling.is_dir() or not spelling.samefile(root):
        pytest.skip("This volume does not provide that macOS spelling")
    monkeypatch.setenv("XDG_STATE_HOME", str(spelling))
    config = configure(base / "config", "ONE")
    pack = config / "orchestration/workflow-pack.yml"
    pack.write_text("repository: example/pack\nrevision: " + "a" * 40 + "\n")
    project = Project(config)
    original = project.bind()
    pack.write_text("repository: example/pack\nrevision: " + "b" * 40 + "\n")
    selected = project.current(force=True)
    assert selected != original
    return Project(config), original, selected, root


def placement(original, pin):
    watch = dict(grant="active", parent_proof="owner", config=str(pin))
    correction = dict(explicit=True, message_id="answer", order_message_id="work")
    state = dict(
        phase="placing",
        attempts=[dict(correction=correction)],
        correction_message_id="answer",
        correction_order_message_id="work",
        correction_proof=dict(standalone_disposition=dict(sha256="a" * 64)),
        watch_intent=guidance._hash(dict(watch, config=str(original))),
        scope=str(original),
    )
    return standalone.placement_pin(state, watch, pin, str)


def test_retained_architect(history):
    project, original, pin, root = history
    watch = dict(config=str(original))
    assert architect.retained_config(project.selected(), watch) == original
    assert watch == dict(config=str(original))
    assert project.selected() == pin
    physical = root.joinpath(*pin.parts[-5:])
    assert Project.snapshot_owner(physical).identity == project.identity
    if physical != pin:
        # Directory equivalence does not rewrite a previously recorded watch.
        with pytest.raises(delivery.Hold):
            architect.retained_config(pin, dict(config=str(physical.with_name(original.name))))


def test_retained_placement(history):
    project, original, pin, _ = history
    assert placement(original, project.selected()) == original.name
    assert project.selected() == pin


def test_retained_writer_and_changed_settings(history):
    project, original, _, _ = history
    policy = hashlib.sha256(direct._fleet_bytes(original)).hexdigest()
    with (project.config / "orchestration/fleet.yml").open("a") as stream:
        stream.write("\n# changed policy bytes\n")
    changed = project.current(force=True)
    assert hashlib.sha256(direct._fleet_bytes(changed)).hexdigest() != policy
    assert lifecycle._writer_policy(changed, {}, policy, {}, {}) == policy
    with pytest.raises(delivery.Hold):
        lifecycle._writer_policy(changed, {}, "0" * 64, {}, {})
    with pytest.raises(delivery.Hold):
        architect.retained_config(changed, dict(config=str(original)))
    assert placement(original, changed) is None
    assert project.selected() == changed


def test_different_root_and_links_are_not_owners(history, monkeypatch):
    project, original, pin, root = history
    other = root.parent / "other"
    shutil.copytree(root, other)
    monkeypatch.setenv("XDG_STATE_HOME", str(other))
    assert Project.snapshot_owner(pin) is None
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    assert Project.snapshot_owner(other.joinpath(*pin.parts[-5:])) is None
    linked = root.parent / "mount"
    with pytest.raises(SelectionError):
        Project.snapshot_owner(linked.joinpath(*pin.parts[-5:]))
    other_project = Project(configure(root.parent / "second", "TWO"))
    different = other_project.bind()
    with pytest.raises(delivery.Hold):
        architect.retained_config(different, dict(config=str(original)))
    assert project.selected() == pin


def test_unverified_history_is_refused(history):
    project, original, pin, _ = history
    linked = original.with_name("f" * 64)
    linked.symlink_to(original)
    with pytest.raises(SelectionError):
        Project.snapshot_owner(linked)
    linked.unlink()
    pack = original / "orchestration/workflow-pack.yml"
    pack.chmod(0o600)
    pack.write_text("repository: example/pack\nrevision: " + "c" * 40 + "\n")
    with pytest.raises(SelectionError):
        Project.snapshot_owner(original)
    with pytest.raises(SelectionError):
        architect.retained_config(pin, dict(config=str(original)))
    assert project.selected() == pin

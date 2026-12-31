"""The versioned registration record and one local project selection contract."""

from __future__ import annotations

import errno
import io
import json
import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import guidance, registration  # noqa: E402
from kontor_fleet.__main__ import main  # noqa: E402
from kontor_fleet.project import (  # noqa: E402
    OtherConfiguration,
    Project,
    SelectionError,
    Unregistered,
    enrolled,
)
from test_fleet_project import configure  # noqa: E402


def write_record(project: Project, value: dict) -> None:
    project.record.write_text(json.dumps(value))
    project.record.chmod(0o600)


def binding_record(project: Project) -> dict:
    return {
        "schema_version": 1,
        "config_dir": str(project.config),
        "project": project.identity,
        "source": "local",
    }


def _state_alias(root, variant):
    """Create a state folder and return its canonical path and a physical alias."""
    if variant in {"composed", "decomposed"}:
        import unicodedata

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


def test_bind_writes_versioned_record_and_upgrades_legacy_on_same_binding(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()

    record = json.loads(project.record.read_text())
    assert record["schema_version"] == 1
    assert record["config_dir"] == str(config)
    assert record["project"] == project.identity
    assert len(record["project"]) == 64
    assert record["source"] == "local"
    assert stat.S_IMODE(project.record.stat().st_mode) == 0o600

    legacy = {key: value for key, value in record.items() if key != "schema_version"}
    project.record.write_text(json.dumps(legacy))
    project.record.chmod(0o600)
    assert project._profile()["config_dir"] == str(config)
    project.bind()
    upgraded = json.loads(project.record.read_text())
    assert upgraded["schema_version"] == 1
    assert upgraded["config_dir"] == str(config)
    assert stat.S_IMODE(project.record.stat().st_mode) == 0o600


def test_changed_binding_needs_explicit_rebind_and_failure_restores_record(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    original = project.record.read_bytes()
    shared = (tmp_path / "shared.yml").resolve()
    shared.write_text("invalid: true\n")

    valid_shared = (tmp_path / "valid-shared.yml").resolve()
    shutil.copyfile(config / "orchestration/fleet.yml", valid_shared)
    with pytest.raises(SelectionError, match="cannot be silently replaced"):
        project.bind(shared=valid_shared)
    assert project.record.read_bytes() == original
    with pytest.raises(SelectionError, match="cannot be silently replaced"):
        project.bind(shared=shared)
    assert project.record.read_bytes() == original
    with pytest.raises(SelectionError):
        project.bind(shared=shared, rebind=True)
    assert project.record.read_bytes() == original

    project.bind(shared=valid_shared, rebind=True)
    record = json.loads(project.record.read_text())
    assert record["schema_version"] == 1
    assert record["shared_fleet"] == str(valid_shared)
    assert project.current().is_dir()
    assert enrolled() == config


def test_rebind_moves_one_project_without_changing_identity(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    pin = project.bind()
    moved = (tmp_path / "moved/configs").resolve()
    moved.parent.mkdir()
    config.rename(moved)
    assert not config.exists()

    other = Project(moved)
    assert other.identity == project.identity
    with pytest.raises(SelectionError, match="cannot be silently replaced"):
        other.bind()
    assert json.loads(other.record.read_text())["config_dir"] == str(config)
    other.bind(rebind=True)
    assert json.loads(other.record.read_text())["config_dir"] == str(moved)
    assert Project(moved).current() == pin
    assert enrolled() == moved


@pytest.mark.parametrize(
    "note",
    [
        "relative/path",
        "/tmp/../etc",
        "//private/tmp",
        "///private/tmp",
        "/private//tmp",
        "/private/tmp/",
        "/private/./tmp",
        "/private/tmp/.",
        "/private/tmp/a\x00b",
    ],
)
def test_registration_rejects_invalid_legacy_watch_note_syntax(
    tmp_path, monkeypatch, note
):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    write_record(project, dict(binding_record(project), legacy_watch_config_dir=note))
    with pytest.raises(SelectionError, match="Invalid legacy watcher"):
        registration.read(project.record)


def test_registration_rejects_legacy_watch_note_on_tracked_source(
    tmp_path, monkeypatch
):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    write_record(
        project,
        dict(
            binding_record(project),
            source="tracked",
            legacy_watch_config_dir=str(config),
        ),
    )
    with pytest.raises(SelectionError, match="Invalid legacy watcher"):
        registration.read(project.record)


def test_registration_rejects_nul_in_config_dir(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    root = tmp_path.resolve()
    config = configure(root / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    other = Project(configure(root / "two/configs", "TWO").resolve())
    other.bind()
    write_record(project, dict(binding_record(project), config_dir=str(config) + "\x00"))
    with pytest.raises(SelectionError, match="canonical folder"):
        registration.read(project.record)
    with pytest.raises(SelectionError):
        enrolled()


@pytest.mark.parametrize("surrogate", ["\ud800", "\udfff"])
def test_registration_rejects_lone_surrogates_like_rust(
    tmp_path, monkeypatch, surrogate
):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    for body in (
        dict(binding_record(project), legacy_watch_config_dir=str(config) + surrogate),
        dict(binding_record(project), config_dir=str(config) + surrogate),
    ):
        write_record(project, body)
        with pytest.raises(SelectionError, match="unreadable") as raised:
            registration.read(project.record)
        assert str(project.record) in str(raised.value)
        assert surrogate not in str(raised.value)


@pytest.mark.parametrize("rebind", [False, True])
def test_bind_repairs_invalid_surrogate_note_and_revokes_old_origin(
    tmp_path, monkeypatch, rebind
):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    _, alias = _legacy_alias(root, "leaf")
    project = Project(alias)
    pin = project.bind()
    legacy = {
        "config_dir": str(alias),
        "project": project.identity,
        "source": "local",
    }
    write_record(project, legacy)
    old_origin = guidance._hash(legacy)
    assert project.bind() == pin
    migrated = json.loads(project.record.read_text())
    assert migrated["config_dir"] == str(project.config)
    assert migrated["legacy_watch_config_dir"] == str(alias)
    assert project.local_watch_origin(pin, retained=False) == old_origin

    write_record(
        project,
        dict(migrated, legacy_watch_config_dir=str(alias) + "\ud800"),
    )
    with pytest.raises(SelectionError, match="unreadable"):
        project.local_watch_origin(pin, retained=False)
    assert project.bind(rebind=rebind) == pin
    repaired = json.loads(project.record.read_text())
    assert "legacy_watch_config_dir" not in repaired
    assert repaired["config_dir"] == str(project.config)
    assert project.local_watch_origin(pin, retained=False) != old_origin
    assert registration.read(project.record)["config_dir"] == str(project.config)


@pytest.mark.parametrize(
    ("body", "message"),
    [
        ({"schema_version": 99}, "Unsupported project registration schema_version."),
        ({"schema_version": "1"}, "Unsupported project registration schema_version."),
        ({"schema_version": True}, "Unsupported project registration schema_version."),
        ({"project": "not-a-digest"}, "has no valid project identity"),
        ({"config_dir": "relative/path"}, "absolute folder"),
        ({"source": "elsewhere"}, "unknown source"),
    ],
)
def test_registration_rejects_malformed_or_future_records(tmp_path, monkeypatch, body, message):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    invalid = dict(binding_record(project), **body)
    write_record(project, invalid)
    with pytest.raises(SelectionError) as raised:
        registration.read(project.record)
    assert message in str(raised.value)
    with pytest.raises(SelectionError):
        enrolled()


def test_registration_rejects_unreadable_linked_or_writable_records(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    original = project.record.read_bytes()

    project.record.write_text("SECRET_BODY {")
    project.record.chmod(0o600)
    with pytest.raises(SelectionError, match="unreadable") as raised:
        registration.read(project.record)
    assert "SECRET_BODY" not in str(raised.value)
    assert str(project.record) in str(raised.value)
    assert "--config-dir" not in str(raised.value)

    project.record.write_bytes(original)
    project.record.chmod(0o666)
    with pytest.raises(SelectionError, match="writable"):
        registration.read(project.record)

    project.record.unlink()
    target = tmp_path / "outside-record.json"
    target.write_bytes(original)
    target.chmod(0o600)
    project.record.symlink_to(target)
    with pytest.raises(SelectionError, match="not a regular file"):
        registration.read(project.record)


def test_enrolled_verifies_identity_path_and_names_missing_folders(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    valid = binding_record(project)

    write_record(project, dict(valid, project="0" * 64))
    with pytest.raises(SelectionError, match="does not match the selected project"):
        enrolled()
    with pytest.raises(OtherConfiguration):
        project._profile()

    write_record(project, dict(valid, schema_version=99))
    with pytest.raises(SelectionError, match="Unsupported project registration"):
        project._profile()

    alias = (tmp_path / "alias").resolve()
    alias.symlink_to(config, target_is_directory=True)
    write_record(project, dict(valid, config_dir=str(alias)))
    with pytest.raises(SelectionError, match="is a link"):
        enrolled()

    parent_alias = tmp_path / "parent"
    parent_alias.mkdir()
    (parent_alias / "alias").symlink_to(config.parent, target_is_directory=True)
    write_record(
        project,
        dict(valid, config_dir=str(parent_alias / "alias" / config.name)),
    )
    with pytest.raises(SelectionError, match="does not match its recorded path"):
        enrolled()

    gone = tmp_path / "missing-volume/config"
    write_record(project, dict(valid, config_dir=str(gone)))
    with pytest.raises(SelectionError) as raised:
        enrolled()
    assert "Registered project config folder is missing" in str(raised.value)
    assert str(gone) in str(raised.value)


def test_enrolled_chooses_the_deepest_workspace_and_refuses_ambiguous_choices(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    folders = []
    for name, key in (("one", "ONE"), ("two", "TWO")):
        workspace = (tmp_path / f"workspace-{name}").resolve()
        workspace.mkdir()
        (workspace / "modules.yml").write_text("version: 1\nmodules: []\n")
        folder = workspace / "config"
        configure(folder, key)
        entry = folder / "orchestration/orchestration.yml"
        document = yaml.safe_load(entry.read_text())
        document["project"]["repository_catalog"] = "modules.yml"
        entry.write_text(yaml.safe_dump(document))
        Project(folder).bind()
        folders.append(folder)

    inside = folders[1].parent / "nested"
    inside.mkdir()
    monkeypatch.chdir(inside)
    assert enrolled() == folders[1]
    monkeypatch.chdir(tmp_path)
    with pytest.raises(SelectionError) as raised:
        enrolled()
    message = str(raised.value)
    assert "2 registered private folders" in message
    assert str(folders[0]) in message and str(folders[1]) in message


def test_registered_folder_without_identity_or_with_changed_identity_refuses(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one/configs", "ONE").resolve()
    project = Project(config)
    project.bind()
    entry = config / "orchestration/orchestration.yml"
    original = entry.read_bytes()
    document = yaml.safe_load(original)
    del document["project"]["resource_roots"]
    entry.write_text(yaml.safe_dump(document))
    with pytest.raises(SelectionError, match="cannot be verified"):
        enrolled()
    entry.write_bytes(original)
    changed = yaml.safe_load(original)
    changed["project"]["resource_roots"]["project"] = "org/OTHER"
    entry.write_text(yaml.safe_dump(changed))
    with pytest.raises(SelectionError, match="does not match the selected project"):
        enrolled()


class _Terminal(io.StringIO):
    def isatty(self) -> bool:
        return True


def test_python_cli_uses_relative_bind_registered_show_and_interactive_prompt(tmp_path, monkeypatch, capsys):
    state = (tmp_path / "state").resolve()
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    root = tmp_path.resolve()
    monkeypatch.chdir(root)
    configure(root / "settings", "ONE")
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", "settings", "bind"])
    assert main() == 0
    bound = json.loads(capsys.readouterr().out)
    record = json.loads((state / "kontor/projects" / bound["project"] / "source.json").read_text())
    assert record["schema_version"] == 1
    assert record["config_dir"] == str((root / "settings").resolve())

    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "show"])
    assert main() == 0
    shown = json.loads(capsys.readouterr().out)
    assert shown["config_dir"] == bound["config_dir"]
    assert shown["snapshot"] == bound["snapshot"]

    fresh = (tmp_path / "fresh").resolve()
    fresh.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(fresh))
    monkeypatch.chdir(fresh)
    configure(fresh / "settings", "TWO")
    error = _Terminal()
    monkeypatch.setattr(sys, "stderr", error)
    monkeypatch.setattr(
        sys,
        "stdin",
        SimpleNamespace(isatty=lambda: True, readline=lambda: "settings\n"),
    )
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "bind"])
    assert main() == 0
    assert "Project configuration folder:" in error.getvalue()
    prompted = json.loads(capsys.readouterr().out)
    assert prompted["project"] == Project((fresh / "settings").resolve()).identity

    monkeypatch.setattr(
        sys,
        "stdin",
        SimpleNamespace(isatty=lambda: True, readline=lambda: "not-a-folder\n"),
    )
    error = _Terminal()
    monkeypatch.setattr(sys, "stderr", error)
    assert main() == 0
    assert "Project configuration folder:" not in error.getvalue()
    again = json.loads(capsys.readouterr().out)
    assert again["snapshot"] == prompted["snapshot"]


def test_python_plan_uses_registered_project_without_a_config_flag(tmp_path, monkeypatch, capsys):
    from test_plan_commands import plan_text

    state = (tmp_path / "state").resolve()
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(tmp_path / "settings", "ONE").resolve()
    entry = config / "orchestration/orchestration.yml"
    document = yaml.safe_load(entry.read_text())
    document["project"]["tracker"] = {"project_key": "ONE"}
    entry.write_text(yaml.safe_dump(document))
    Project(config).bind()
    plan = tmp_path / "plan.md"
    plan.write_text(plan_text().replace("DEMO", "ONE"))
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "plan", "sync", str(plan)])
    assert main() == 0
    capsys.readouterr()
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "plan", "validate", str(plan)])
    assert main() == 0
    assert "PASS" in capsys.readouterr().out


def test_python_cli_without_any_selection_is_held_by_name(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "bind"])
    monkeypatch.setattr(sys, "stdin", SimpleNamespace(isatty=lambda: False, readline=lambda: ""))
    assert main() == 1
    captured = capsys.readouterr()
    assert json.loads(captured.out) == {"status": "held", "operation": "bind"}
    assert "no project config folder to bind: run `kontor fleet bind --config-dir <path>`" in captured.err

    with pytest.raises(Unregistered):
        enrolled()

def test_python_cli_ignores_old_asma_pointer_and_resolves_relative_override(tmp_path, monkeypatch, capsys):
    state = (tmp_path / "state").resolve()
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    root = tmp_path.resolve()
    monkeypatch.chdir(root)
    first = configure(root / "first", "ONE").resolve()
    second = configure(root / "second", "TWO").resolve()
    pointer = tmp_path / "xdg/asma/kontor-config-dir"
    pointer.parent.mkdir(parents=True)
    pointer.write_text(f"{first}\n")
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "xdg"))

    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "show"])
    monkeypatch.setattr(sys, "stdin", SimpleNamespace(isatty=lambda: False, readline=lambda: ""))
    assert main() == 1
    captured = capsys.readouterr()
    assert "no registered private folders" in captured.err

    Project(first).bind()
    record_before = Project(first).record.read_bytes()
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", "second", "show"])
    monkeypatch.setenv("KONTOR_CONFIG_DIR", "first")
    assert main() == 0
    chosen = json.loads(capsys.readouterr().out)
    assert chosen["config_dir"] == str(second)
    assert Project(first).record.read_bytes() == record_before

    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "show"])
    monkeypatch.setenv("KONTOR_CONFIG_DIR", "second")
    assert main() == 0
    environment = json.loads(capsys.readouterr().out)
    assert environment["config_dir"] == str(second)
    assert Project(first).record.read_bytes() == record_before


def test_python_cli_bind_requires_explicit_rebind_for_a_changed_binding(tmp_path, monkeypatch, capsys):
    state = (tmp_path / "state").resolve()
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    root = tmp_path.resolve()
    monkeypatch.chdir(root)
    first = configure(root / "first", "ONE").resolve()
    moved = (root / "moved").resolve()
    moved.parent.mkdir(exist_ok=True)
    Project(first).bind()
    original = Project(first).record.read_bytes()
    first.rename(moved)

    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", "moved", "bind"])
    assert main() == 1
    captured = capsys.readouterr()
    assert json.loads(captured.out) == {"status": "held", "operation": "bind"}
    assert "--rebind" in captured.err
    assert Project(moved).record.read_bytes() == original

    monkeypatch.setattr(
        sys,
        "argv",
        ["kontor_fleet", "--config-dir", "moved", "bind", "--rebind"],
    )
    assert main() == 0
    capsys.readouterr()
    assert json.loads(Project(moved).record.read_text())["config_dir"] == str(moved)
    assert enrolled() == moved


def test_missing_workspace_never_selects_a_foreign_default(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    for key in ("ONE", "TWO"):
        root = tmp_path / key
        config = configure(root / "config", key).resolve()
        (root / "modules.yml").write_text("modules: []\n")
        file = config / "orchestration/orchestration.yml"
        doc = yaml.safe_load(file.read_text())
        doc["project"]["repository_catalog"] = "modules.yml"
        file.write_text(yaml.safe_dump(doc))
        Project(config).bind()
    (tmp_path / "ONE/config").rename(tmp_path / "ONE/offline")
    for cwd in (tmp_path / "ONE", tmp_path):
        monkeypatch.chdir(cwd)
        with pytest.raises(SelectionError, match="ONE/config"):
            enrolled()
    monkeypatch.chdir(tmp_path / "TWO")
    assert enrolled() == (tmp_path / "TWO/config").resolve()


@pytest.mark.parametrize("tracked", [False, True])
@pytest.mark.parametrize("alias", [False, True])
def test_nested_or_tracked_project_never_inherits_parent(tmp_path, monkeypatch, tracked, alias):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    for key, root in [("OUTER", tmp_path/"outer"), ("INNER", tmp_path/"outer/app")]:
        config = configure(root / "ops/kontor", key).resolve()
        (root / "modules.yml").write_text("modules: []\n")
        file = config / "orchestration/orchestration.yml"
        doc = yaml.safe_load(file.read_text())
        doc["project"]["repository_catalog"] = "modules.yml"
        file.write_text(yaml.safe_dump(doc))
        owner = Project(config)
        owner.bind()
    if alias:
        upper = tmp_path.resolve() / "OUTER"
        if not upper.is_dir() or not upper.samefile(root.parent):
            pytest.skip("case-sensitive volume")
        spelling = upper / config.relative_to(root.parent.resolve())
        write_record(owner, dict(binding_record(owner), config_dir=str(spelling),
                                 source="tracked" if tracked else "local"))
    elif tracked:
        write_record(owner, dict(binding_record(owner), source="tracked"))
    if alias or not tracked:
        config.rename(config.with_name("offline"))
    monkeypatch.chdir(root)
    with pytest.raises(SelectionError):
        enrolled()


@pytest.mark.parametrize("first", [True, False])
def test_interrupted_publication_keeps_old_selection(tmp_path, monkeypatch, first):
    from kontor_fleet import registration
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    old = Project(configure(tmp_path / "old", "ONE").resolve())
    if not first:
        before = old.bind()
    new = Project(configure(tmp_path / "new", "ONE").resolve())
    (new.config / "changed.yml").write_text("new: true\n")
    def interrupt(*args):
        if not first:
            assert old.selected() == before
        raise KeyboardInterrupt
    with monkeypatch.context() as local:
        local.setattr(registration, "write", interrupt)
        with pytest.raises(KeyboardInterrupt):
            new.bind(rebind=True)
    if first:
        assert not new.selector.exists() and not new.record.exists()
    else:
        assert enrolled() == old.config and old.selected() == before
    assert new.bind(rebind=True) == new.selected()


def test_interrupted_selector_mirror_recovers_committed_snapshot(tmp_path, monkeypatch):
    from kontor_fleet import tracking
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    old = Project(configure(tmp_path / "old", "ONE").resolve())
    before = old.bind()
    new = Project(configure(tmp_path / "new", "ONE").resolve())
    (new.config / "changed.yml").write_text("new: true\n")
    def interrupt(*args):
        raise KeyboardInterrupt
    with monkeypatch.context() as local:
        local.setattr(tracking, "write_selection", interrupt)
        with pytest.raises(KeyboardInterrupt):
            new.bind(rebind=True)
    assert enrolled() == new.config
    committed = new.selected()
    assert committed != before
    assert new.bind() == new.selected() == committed
    assert new.selector.read_text().strip() == str(committed)


def test_rebind_readers_never_see_failed_proposal(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    old = Project(configure(tmp_path / "old", "ONE").resolve())
    old.bind()
    proposed = Project(configure(tmp_path / "new", "ONE").resolve())
    seen = []
    from kontor_fleet import project as module

    original = module._read_local

    def fail(folder, shared):
        if folder == proposed.config:
            seen.append(enrolled())
            raise SelectionError("injected")
        return original(folder, shared)

    monkeypatch.setattr(module, "_read_local", fail)
    with pytest.raises(SelectionError, match="injected"):
        proposed.bind(rebind=True)
    assert seen == [old.config]
    assert enrolled() == old.config


def test_plain_show_preserves_selection_and_history(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "test", "ONE").resolve())
    saved = project.bind()
    (project.config / "pending.yml").write_text("pending: true\n")
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", str(project.config), "show"])
    assert main() == 0
    assert project.selected() == saved
    assert list(project.history.iterdir()) == [saved]


def test_invalid_source_and_linked_project_are_refused(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "test", "ONE").resolve())
    project.bind()
    write_record(project, dict(binding_record(project), source=[]))
    with pytest.raises(SelectionError):
        enrolled()
    write_record(project, binding_record(project))
    outside = tmp_path / "outside"
    project.state.rename(outside)
    project.state.symlink_to(outside)
    with pytest.raises(SelectionError):
        enrolled()


@pytest.mark.parametrize("key", ["ON", "NO", "2026-12-28", "1_000", "010"])
def test_identity_uses_yaml_core_strings(tmp_path, monkeypatch, key):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    config = configure(tmp_path / "one", "ONE").resolve()
    entry = config / "orchestration/orchestration.yml"
    entry.write_text(entry.read_text().replace("key: ONE", f"key: {key}").replace("org/ONE", "yes"))
    project = Project(config)
    project.bind()
    assert enrolled() == config
    entry.write_text(entry.read_text().replace(f"key: {key}", f"key: '{key}'").replace(": yes", ": 'yes'"))
    assert Project(config).identity == project.identity


def test_explicit_input_preserves_parent_traversal_and_refuses_empty(tmp_path, monkeypatch):
    from kontor_fleet.__main__ import _resolved_input
    config = configure(tmp_path / "inner/config", "ONE").resolve()
    (tmp_path / "link").symlink_to(config)
    assert _resolved_input(tmp_path / "link/../config") == config
    assert _resolved_input(config / "orchestration/..") == config
    for tail in ("nonexistent/..", "nonexistent/../../config", "orchestration/orchestration.yml/.."):
        with pytest.raises(OSError):
            _resolved_input(config / tail)
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", "", "show"])
    with pytest.raises(SystemExit) as refused:
        main()
    assert refused.value.code == 2


@pytest.mark.parametrize("extension", ['"extra": [{"x":1,"x":2}]', '"extra":NaN',
                                       '"extra":1e400', '"pending_snapshot":"unknown"'])
def test_invalid_extra_fields_fail_closed(tmp_path, monkeypatch, extension):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one", "ONE").resolve())
    project.bind()
    project.record.write_text("{" + extension + "," + project.record.read_text()[1:])
    with pytest.raises(SelectionError):
        enrolled()


def test_missing_selector_names_recovery_without_writing(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one", "ONE").resolve())
    project.bind()
    project.selector.unlink()
    with pytest.raises(SelectionError, match="show --sync"):
        project.selected()
    assert not project.selector.exists()


def test_entry_cache_isolated_from_settings_and_mutable_callers():
    from kontor_fleet import direct
    direct._parsed.cache_clear()
    raw = b"key: ON"
    first = direct.load_entry(raw)
    assert first["key"] == "ON"
    first["key"] = "changed"
    assert direct.load_entry(raw)["key"] == "ON"
    assert direct.load_settings(raw)["key"] is True
    assert direct._parsed.cache_info().hits == 1
    assert direct._parsed.cache_info().misses == 2


@pytest.mark.parametrize("key", ["0o17", "1e3", ".5e1", "-.5e1", "+.5E1", "+.5", "-.5"])
def test_identity_rejects_yaml_core_number(key):
    from kontor_fleet import direct
    assert not isinstance(direct.load_entry(f"key: {key}".encode())["key"], str)
    assert direct.load_entry(f"key: '{key}'".encode())["key"] == key


def test_published_mirror_failure_reports_active_binding(tmp_path, monkeypatch):
    from kontor_fleet import tracking
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "project", "ONE").resolve())
    def fail(*args):
        raise OSError("mirror unavailable")
    with monkeypatch.context() as local:
        local.setattr(tracking, "write_selection", fail)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind()
    assert enrolled() == project.config
    assert project.bind() == project.selected()


@pytest.mark.parametrize("kind", ["tracked", "missing", "same", "nested"])
def test_published_and_unavailable_registrations(tmp_path, monkeypatch, kind):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    repo = root / "release"
    pin = configure(root / "cache", "ONE").resolve()
    checkout = repo / "module"
    checkout.mkdir(parents=True)
    folder = {"same": repo / "config", "nested": repo / "other/config"}.get(kind, root / "other/config")
    project = Project(configure(folder, "ONE" if kind == "same" else "TWO"))
    project.bind()
    if kind == "missing":
        folder.rename(root / "moved")
    else:
        write_record(project, dict(binding_record(project), source="tracked"))
    before = project.record.read_bytes()
    for task in (False, True):
        monkeypatch.chdir(root)
        with pytest.raises(SelectionError):
            enrolled(published=(repo, pin), task=task)
        monkeypatch.chdir(checkout)
        if kind == "nested":
            with pytest.raises(SelectionError, match="unavailable"):
                enrolled(published=(repo, pin), task=task)
        else:
            assert enrolled(published=(repo, pin), task=task) == pin
    assert project.record.read_bytes() == before


@pytest.mark.parametrize("tracked", [False, True])
def test_identity_change_never_reclaims_a_bound_folder(tmp_path, monkeypatch, tracked):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    original = Project(configure(root / "one/config", "ONE"))
    original.bind()
    if tracked:
        write_record(original, dict(binding_record(original), source="tracked"))
    saved = original.record.read_bytes()
    other = configure(root / "two/config", "TWO")
    (other.parent / "modules.yml").write_text("version: 1\nmodules: []\n")
    entry = other / "orchestration/orchestration.yml"
    doc = yaml.safe_load(entry.read_text())
    doc["project"]["repository_catalog"] = "modules.yml"
    entry.write_text(yaml.safe_dump(doc))
    Project(other).bind()
    entry = original.config / "orchestration/orchestration.yml"
    doc = yaml.safe_load(entry.read_text())
    doc["project"]["resource_roots"]["project"] = "org/CHANGED"
    entry.write_text(yaml.safe_dump(doc))
    changed = Project(original.config)
    for flag in (False, True):
        with pytest.raises(SelectionError, match="another project"):
            changed.bind(rebind=flag)
    assert not changed.record.exists()
    assert saved == original.record.read_bytes()
    monkeypatch.chdir(other.parent)
    assert enrolled() == other
    monkeypatch.chdir(original.config.parent)
    with pytest.raises(SelectionError):
        enrolled()
    # Preserve and isolate an existing pair of contradictory legacy records.
    changed.state.mkdir(exist_ok=True)
    write_record(changed, dict(binding_record(changed), source="tracked" if tracked else "local"))
    with pytest.raises(SelectionError):
        enrolled()
    monkeypatch.chdir(other.parent)
    assert enrolled() == other
    assert saved == original.record.read_bytes()

@pytest.mark.parametrize("tracked", [False, True])
@pytest.mark.parametrize("variant", ["leaf", "parent", "volume", "unicode"])
def test_physical_owner_and_reversible_recovery(tmp_path, monkeypatch, tracked, variant):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    normal = configure(root / "Work/config", "ONE")
    if variant == "unicode":
        import unicodedata
        normal = normal.rename(normal.with_name("café"))
        alias = normal.with_name(unicodedata.normalize("NFD", normal.name))
    elif variant == "volume":
        alias = Path("/System/Volumes/Data") / normal.relative_to("/")
    elif variant == "parent":
        alias = normal.parent.with_name("work") / normal.name
    else:
        alias = normal.with_name("CONFIG")
    if not alias.exists() or not alias.samefile(normal):
        pytest.skip("filesystem does not expose this alias")
    original = Project(alias)
    original.bind()
    assert original.config == Project(normal).config
    record = binding_record(original)
    if tracked:
        record["source"] = "tracked"
    # A previous release could persist either spelling.
    record["config_dir"] = str(alias)
    write_record(original, record)
    if not tracked:
        assert enrolled() == original.config
        original.bind()
        assert registration.read(original.record)["config_dir"] == str(original.config)
        write_record(original, record)
    saved = original.record.read_bytes()
    entry = normal / "orchestration/orchestration.yml"
    doc = yaml.safe_load(entry.read_text())
    doc["project"]["resource_roots"]["project"] = "org/CHANGED"
    entry.write_text(yaml.safe_dump(doc))
    changed = Project(normal)
    for folder in (normal, alias):
        with pytest.raises(SelectionError, match="private backup") as caught:
            Project(folder).bind(rebind=True)
        assert str(original.record) in str(caught.value)
    assert original.record.read_bytes() == saved and not changed.record.exists()
    changed.state.mkdir(exist_ok=True)
    write_record(changed, binding_record(changed))
    with pytest.raises(SelectionError, match="private backup"):
        enrolled()
    backup = root / "backup"
    original.record.rename(backup)
    assert enrolled() == changed.config and backup.read_bytes() == saved
    backup.rename(original.record)
    with pytest.raises(SelectionError):
        enrolled()


@pytest.mark.parametrize("obstacle", ["link", "file", "denied"])
def test_invalid_tracked_path_only_holds_its_own_workspace(tmp_path, monkeypatch, obstacle):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    old = Project(configure(root / "a/work/config", "A"))
    old.bind()
    write_record(old, dict(binding_record(old), source="tracked"))
    saved = old.record.read_bytes()
    other = configure(root / "b/config", "B")
    (other.parent / "modules.yml").write_text("version: 1\nmodules: []\n")
    entry = other / "orchestration/orchestration.yml"
    doc = yaml.safe_load(entry.read_text())
    doc["project"]["repository_catalog"] = "modules.yml"
    entry.write_text(yaml.safe_dump(doc))
    project = Project(other)
    project.bind()
    moved = old.config.parent.rename(root / "moved")
    if obstacle == "link":
        old.config.parent.symlink_to(moved, target_is_directory=True)
    elif obstacle == "file":
        old.config.parent.touch()
    else:
        old.config.parent.mkdir()
        stat_path = Path.stat
        def inaccessible(path, *args, **kwargs):
            if path == old.config:
                raise PermissionError("unsearchable")
            return stat_path(path, *args, **kwargs)
        monkeypatch.setattr(Path, "stat", inaccessible)
    monkeypatch.chdir(other.parent)
    assert enrolled() == other
    project.bind()
    assert enrolled(published=(other.parent, other), task=True) == other
    monkeypatch.chdir(root / "a")
    with pytest.raises(SelectionError):
        enrolled()
    assert old.record.read_bytes() == saved


def test_explicit_rebind_after_move_preserves_old_link(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    old = Project(configure(root / "a/config", "A"))
    old.bind()
    moved = old.config.rename(root / "moved")
    old.config.symlink_to(moved, target_is_directory=True)
    with pytest.raises(SelectionError):
        enrolled()
    new = Project(moved)
    with pytest.raises(SelectionError):
        new.bind()
    new.bind(rebind=True)
    assert enrolled() == moved and old.config.is_symlink()
    assert registration.read(old.record)["config_dir"] == str(moved)


def test_retired_owner_requires_its_original_backup(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    original = Project(configure(root / "a/config", "A"))
    original.bind()
    backup = original.record.rename(root / "backup")
    selector = original.selector.read_bytes()
    for rebind in (False, True):
        with pytest.raises(SelectionError, match="original backup"):
            original.bind(rebind=rebind)
    assert original.selector.read_bytes() == selector and not original.record.exists()
    backup.rename(original.record)
    assert enrolled() == original.config


@pytest.mark.parametrize("source", ["local", "tracked"])
def test_bind_unrelated_projects_despite_symlink_loop(tmp_path, monkeypatch, source):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    a = Project(configure(root / "a/config", "A"))
    b = Project(configure(root / "b/config", "B"))
    a.bind()
    b.bind()
    write_record(a, dict(binding_record(a), source=source))
    saved = a.record.read_bytes()
    old = a.config.parent
    old.rename(root / "moved")
    old.symlink_to(old, target_is_directory=True)
    b.bind()
    c = Project(configure(root / "c/config", "C"))
    c.bind()
    assert b.selected().is_dir() and c.selected().is_dir()
    assert old.is_symlink() and a.record.read_bytes() == saved
    with pytest.raises((SelectionError, OSError)):
        enrolled()


def test_bind_propagates_unexpected_filesystem_errors(tmp_path, monkeypatch):
    import errno

    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    a = Project(configure(root / "a/config", "A"))
    b = Project(configure(root / "b/config", "B"))
    a.bind()

    def io_failure(left, right):
        raise OSError(errno.EIO, "storage unavailable")

    monkeypatch.setattr(Path, "samefile", io_failure)
    with pytest.raises(OSError) as exc:
        b.bind()
    assert exc.value.errno == errno.EIO and not b.record.exists()


def _legacy_alias(root, variant, key="ONE"):
    normal = configure(root / "Work/config", key)
    if variant in {"composed", "decomposed"}:
        import unicodedata

        stored = unicodedata.normalize("NFD" if variant == "composed" else "NFC", "café")
        normal = normal.rename(normal.with_name(stored))
        typed = unicodedata.normalize("NFC" if variant == "composed" else "NFD", "café")
        alias = normal.with_name(typed)
    elif variant == "leaf":
        alias = normal.with_name("CONFIG")
    elif variant == "parent":
        alias = normal.parent.with_name("work") / normal.name
    elif variant == "volume":
        alias = Path("/System/Volumes/Data") / normal.relative_to("/")
    else:
        alias = normal
    if alias != normal and (not alias.exists() or not alias.samefile(normal)):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    return normal, alias


@pytest.mark.parametrize(
    "variant", ["normal", "leaf", "parent", "composed", "decomposed", "volume"]
)
def test_legacy_alias_watch_origin_survives_upgrade_and_publication(
    tmp_path, monkeypatch, variant
):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    normal, alias = _legacy_alias(root, variant)
    project = Project(alias)
    pin = project.bind()
    legacy = {
        "config_dir": str(alias),
        "project": project.identity,
        "source": "local",
    }
    write_record(project, legacy)
    old_origin = guidance._hash(legacy)
    saved = project.record.read_bytes()
    assert project.local_watch_origin(pin, retained=False) == old_origin
    assert project.record.read_bytes() == saved

    assert project.bind() == pin
    upgraded = json.loads(project.record.read_text())
    assert upgraded["schema_version"] == 1
    assert upgraded["config_dir"] == str(project.config)
    if str(alias) != str(project.config):
        assert upgraded["legacy_watch_config_dir"] == str(alias)
    else:
        assert "legacy_watch_config_dir" not in upgraded
    assert project.local_watch_origin(pin, retained=False) == old_origin
    assert project.bind() == pin
    assert project.local_watch_origin(pin, retained=False) == old_origin

    write_record(project, legacy)
    with monkeypatch.context() as local:
        local.setattr(
            Project,
            "_finish_publication",
            lambda *args: (_ for _ in ()).throw(OSError("interrupted")),
        )
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind()
    pending = json.loads(project.record.read_text())
    assert pending["schema_version"] == 1 and "pending_snapshot" in pending
    assert pending["config_dir"] == str(project.config)
    assert project.local_watch_origin(pin, retained=False) == old_origin
    assert project.bind() == pin
    finished = json.loads(project.record.read_text())
    assert "pending_snapshot" not in finished
    assert finished["config_dir"] == str(project.config)
    assert project.local_watch_origin(pin, retained=False) == old_origin

    (normal / "pending.yml").write_text("pending: true\n")
    with pytest.raises(SelectionError, match="not the selected snapshot"):
        project.local_watch_origin(pin, retained=False)
    latest = project.bind()
    assert latest != pin
    assert project.local_watch_origin(latest, retained=False) == old_origin
    with pytest.raises(SelectionError, match="Expected the selected local snapshot"):
        project.local_watch_origin(pin, retained=False)
    assert project.local_watch_origin(pin, retained=True) == old_origin


def test_legacy_alias_watch_origin_revokes_on_changes_and_redirects(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    normal, alias = _legacy_alias(root, "leaf")
    shared = root / "shared.yml"
    shutil.copyfile(normal / "orchestration/fleet.yml", shared)
    project = Project(alias)
    pin = project.bind(shared=shared)
    legacy = {
        "config_dir": str(alias),
        "project": project.identity,
        "source": "local",
        "shared_fleet": str(shared),
    }
    write_record(project, legacy)
    old_origin = guidance._hash(legacy)
    project.bind(shared=shared)
    good = json.loads(project.record.read_text())

    other_shared = root / "other.yml"
    shutil.copyfile(shared, other_shared)
    write_record(project, dict(good, shared_fleet=str(other_shared)))
    assert project.local_watch_origin(pin, retained=False) != old_origin
    write_record(project, {k: v for k, v in good.items() if k != "shared_fleet"})
    assert project.local_watch_origin(pin, retained=False) != old_origin
    write_record(project, dict(good, source="tracked"))
    with pytest.raises(SelectionError):
        project.local_watch_origin(pin, retained=False)
    write_record(project, dict(good, project="0" * 64))
    with pytest.raises(OtherConfiguration):
        project.local_watch_origin(pin, retained=False)
    write_record(project, dict(good, config_dir=str(normal.parent)))
    with pytest.raises(OtherConfiguration):
        project.local_watch_origin(pin, retained=False)
    write_record(project, dict(good, schema_version=2))
    with pytest.raises(SelectionError, match="Unsupported project registration"):
        project.local_watch_origin(pin, retained=False)
    write_record(project, dict(good, previous_origin="0" * 64))
    assert project.local_watch_origin(pin, retained=False) == old_origin
    write_record(project, good)

    copy = root / "copy/config"
    shutil.copytree(project.config, copy)
    write_record(project, dict(good, legacy_watch_config_dir=str(copy)))
    with pytest.raises(SelectionError, match="does not match the registered folder"):
        project.local_watch_origin(pin, retained=False)
    assert project.bind(shared=shared) == pin
    repaired = json.loads(project.record.read_text())
    assert "legacy_watch_config_dir" not in repaired
    assert repaired["config_dir"] == str(project.config)
    assert project.local_watch_origin(pin, retained=False) != old_origin
    link = root / "linked-config"
    link.symlink_to(project.config, target_is_directory=True)
    write_record(project, dict(good, legacy_watch_config_dir=str(link)))
    with pytest.raises(SelectionError, match="cannot be verified"):
        project.local_watch_origin(pin, retained=False)
    traversal = str(normal.parent / ".." / normal.parent.name / normal.name)
    write_record(project, dict(good, legacy_watch_config_dir=traversal))
    with pytest.raises(SelectionError, match="Invalid legacy watcher"):
        project.local_watch_origin(pin, retained=False)
    write_record(project, good)
    assert project.local_watch_origin(pin, retained=False) == old_origin

    local = configure(root / "Other/config", "TWO")
    local_alias = local.with_name("CONFIG")
    if not local_alias.exists() or not local_alias.samefile(local):
        pytest.skip("filesystem does not expose case alias")
    second = Project(local_alias)
    second_pin = second.bind()
    second_legacy = {
        "config_dir": str(local_alias),
        "project": second.identity,
        "source": "local",
    }
    write_record(second, second_legacy)
    second_origin = guidance._hash(second_legacy)
    assert second.local_watch_origin(second_pin, retained=False) == second_origin
    second.bind()
    second_good = json.loads(second.record.read_text())
    added = root / "added.yml"
    shutil.copyfile(local / "orchestration/fleet.yml", added)
    write_record(second, dict(second_good, shared_fleet=str(added)))
    assert second.local_watch_origin(second_pin, retained=False) != second_origin


def test_unreleased_schema_alias_grant_is_not_grandfathered(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    _, alias = _legacy_alias(root, "leaf")
    project = Project(alias)
    pin = project.bind()
    unreleased = {
        "schema_version": 1,
        "config_dir": str(alias),
        "project": project.identity,
        "source": "local",
    }
    write_record(project, unreleased)
    old_origin = guidance._hash(unreleased)
    assert project.local_watch_origin(pin, retained=False) != old_origin
    project.bind()
    upgraded = json.loads(project.record.read_text())
    assert upgraded["config_dir"] == str(project.config)
    assert "legacy_watch_config_dir" not in upgraded
    assert project.local_watch_origin(pin, retained=False) != old_origin


def test_legacy_alias_rebind_drops_migration_and_copy_bind_is_refused(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    _, alias = _legacy_alias(root, "leaf")
    project = Project(alias)
    pin = project.bind()
    legacy = {
        "config_dir": str(alias),
        "project": project.identity,
        "source": "local",
    }
    write_record(project, legacy)
    old_origin = guidance._hash(legacy)
    project.bind()
    migrated = project.record.read_bytes()
    moved = root / "moved/config"
    shutil.copytree(project.config, moved)
    other = Project(moved)
    with pytest.raises(SelectionError, match="cannot be silently replaced"):
        other.bind()
    assert project.record.read_bytes() == migrated
    assert project.local_watch_origin(pin, retained=False) == old_origin
    other.bind(rebind=True)
    record = json.loads(other.record.read_text())
    assert record["config_dir"] == str(other.config)
    assert "legacy_watch_config_dir" not in record
    assert other.local_watch_origin(other.selected(), retained=False) != old_origin
    with pytest.raises(OtherConfiguration):
        project.local_watch_origin(pin, retained=False)


def test_local_watch_origin_tracks_only_stable_binding_fields(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    config = configure(root / "a/config", "ONE").resolve()
    project = Project(config)
    pin = project.bind()
    base = project.local_watch_origin(pin, retained=False)
    record = json.loads(project.record.read_text())
    for change in (
        {k: v for k, v in record.items() if k != "schema_version"},
        dict(record, schema_version=1, pending_snapshot=pin.name),
        dict(record, extra_metadata="ignored"),
    ):
        write_record(project, change)
        assert project.local_watch_origin(pin, retained=False) == base
    write_record(project, record)

    shared = root / "shared.yml"
    other_shared = root / "other.yml"
    shutil.copyfile(config / "orchestration/fleet.yml", shared)
    shutil.copyfile(shared, other_shared)
    other = Project(configure(root / "b/config", "TWO").resolve())
    other_pin = other.bind(shared=shared)
    shared_base = other.local_watch_origin(other_pin, retained=False)
    shared_record = json.loads(other.record.read_text())
    write_record(other, dict(shared_record, shared_fleet=str(other_shared)))
    assert other.local_watch_origin(other_pin, retained=False) != shared_base
    write_record(other, shared_record)

    moved = root / "moved/config"
    shutil.copytree(config, moved)
    write_record(project, record)
    rebinding = Project(moved)
    rebinding.bind(rebind=True)
    assert rebinding.local_watch_origin(rebinding.selected(), retained=False) != base
    write_record(project, dict(record, source="tracked"))
    with pytest.raises(SelectionError, match="Expected a local project"):
        project.local_watch_origin(pin, retained=False)


def _workspace_config(root, key):
    workspace = root.resolve()
    workspace.mkdir(parents=True, exist_ok=True)
    (workspace / "modules.yml").write_text("version: 1\nmodules: []\n")
    folder = configure(workspace / "config", key)
    entry = folder / "orchestration/orchestration.yml"
    document = yaml.safe_load(entry.read_text())
    document["project"]["repository_catalog"] = "modules.yml"
    entry.write_text(yaml.safe_dump(document))
    return workspace, folder


def test_stale_record_in_wrong_identity_directory_is_refused_without_hiding_other_project(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    a_ws, a_config = _workspace_config(root / "a", "A")
    moved_ws, moved_config = _workspace_config(root / "moved", "A")
    b_ws, b_config = _workspace_config(root / "b", "B")
    old = Project(a_config)
    old.bind()
    assert Project(moved_config).identity == old.identity
    stale = old.record.read_bytes()
    moved = Project(moved_config)
    moved.bind(rebind=True)
    other = Project(b_config)
    other.bind()
    wrong = root / "state/kontor/projects" / ("f" * 64)
    wrong.mkdir(parents=True, exist_ok=True)
    (wrong / "source.json").write_bytes(stale)
    (wrong / "source.json").chmod(0o600)

    monkeypatch.chdir(a_ws)
    with pytest.raises(SelectionError, match="Unavailable or tracked|does not match"):
        enrolled()
    monkeypatch.chdir(moved_ws)
    assert enrolled() == moved_config
    monkeypatch.chdir(b_ws)
    assert enrolled() == b_config
    monkeypatch.chdir(root)
    with pytest.raises(SelectionError):
        enrolled()
    moved.record.unlink()
    other.record.unlink()
    with pytest.raises(
        SelectionError,
        match="Project record folder does not match the selected project identity",
    ) as raised:
        enrolled()
    assert str(wrong / "source.json") in str(raised.value)


def test_record_write_fsyncs_content_and_directory(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one/configs", "ONE").resolve())
    real_fsync = os.fsync
    calls = []

    def fsync(fd):
        calls.append(stat.S_ISREG(os.fstat(fd).st_mode))
        real_fsync(fd)

    monkeypatch.setattr(registration.os, "fsync", fsync)
    registration.write(project.record, binding_record(project))
    assert calls == ([True, False] if os.name == "posix" else [True])


def test_selector_write_fsyncs_content_and_directory(tmp_path, monkeypatch):
    from kontor_fleet import tracking

    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one/configs", "ONE").resolve())
    pin = project.bind()
    fresh = project.selector.with_name("fresh-selected")
    real_fsync = os.fsync
    calls = []

    def fsync(fd):
        calls.append(stat.S_ISREG(os.fstat(fd).st_mode))
        real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fsync)
        tracking.write_selection(fresh, pin)
    assert calls == ([True, False] if os.name == "posix" else [True])
    assert fresh.read_text() == f"{pin}\n"


def test_unchanged_selector_skips_replace_but_flushes_directory(tmp_path, monkeypatch):
    from kontor_fleet import tracking

    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one/configs", "ONE").resolve())
    pin = project.bind()
    before = project.selector.stat()
    real_fsync = os.fsync
    calls = []

    def fsync(fd):
        calls.append(stat.S_ISREG(os.fstat(fd).st_mode))
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fsync)
        tracking.write_selection(project.selector, pin)
    after = project.selector.stat()
    assert (before.st_ino, before.st_mtime_ns) == (after.st_ino, after.st_mtime_ns)
    assert calls == ([False] if os.name == "posix" else [])


@pytest.mark.parametrize(
    "shape", ["other-root", "altered", "trailing-space", "permissions", "hardlink", "symlink"]
)
def test_write_selection_replaces_invalid_selector_and_flushes_parent(
    tmp_path, monkeypatch, shape
):
    from kontor_fleet import tracking

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "Work/config", "ONE").resolve())
    pin = project.bind()
    target = project.selector
    if shape == "other-root":
        other = root / "Other/history" / pin.name
        other.parent.mkdir(parents=True)
        shutil.copytree(pin, other)
        target.write_bytes(f"{other}\n".encode())
        target.chmod(0o600)
    elif shape == "altered":
        target.write_bytes(f"{pin}\n# altered\n".encode())
        target.chmod(0o600)
    elif shape == "trailing-space":
        target.write_bytes(f"{pin} \n".encode())
        target.chmod(0o600)
    elif shape == "permissions":
        target.chmod(0o644)
    elif shape == "hardlink":
        os.link(target, state / "selector-hardlink")
    else:
        real = state / "selector-target"
        target.rename(real)
        target.symlink_to(real)
    before = target.lstat()
    real_fsync = os.fsync
    calls = []

    def fsync(fd):
        calls.append(stat.S_ISREG(os.fstat(fd).st_mode))
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fsync)
        tracking.write_selection(target, pin)
    assert not target.is_symlink()
    info = target.lstat()
    assert stat.S_ISREG(info.st_mode)
    assert info.st_nlink == 1 and stat.S_IMODE(info.st_mode) == 0o600
    assert target.read_text() == f"{pin}\n"
    assert (info.st_ino, info.st_mtime_ns) != (before.st_ino, before.st_mtime_ns)
    assert calls == ([True, False] if os.name == "posix" else [True])
    assert project.selected() == pin


def test_unchanged_selector_retries_directory_flush(tmp_path, monkeypatch):
    from kontor_fleet import tracking

    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one/configs", "ONE").resolve())
    pin = project.bind()
    before = project.selector.stat()
    real_fsync = os.fsync

    def fail_directory_flush(fd):
        if stat.S_ISDIR(os.fstat(fd).st_mode):
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_directory_flush)
        with pytest.raises(tracking.SelectionPublished) as raised:
            project.current(force=True)
    assert "Repeat the binding command" not in str(raised.value)
    assert "selector" in str(raised.value) and "confirm" in str(raised.value)
    assert (before.st_ino, before.st_mtime_ns) == (
        project.selector.stat().st_ino, project.selector.stat().st_mtime_ns
    )
    calls = []

    def spy_fsync(fd):
        calls.append(stat.S_ISREG(os.fstat(fd).st_mode))
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", spy_fsync)
        assert project.current(force=True) == pin
    assert calls == ([False] if os.name == "posix" else [])


def test_read_only_selector_folder_supports_unchanged_selection_and_sync(
    tmp_path, monkeypatch, capsys
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "one/configs", "ONE").resolve()
    project = Project(config)
    pin = project.bind()
    before = project.selector.stat()
    project.state.chmod(0o500)
    try:
        assert project.selected() == pin
        assert project.current(force=True) == pin
        monkeypatch.setattr(
            sys, "argv", ["kontor_fleet", "--config-dir", str(config), "show", "--sync"]
        )
        assert main() == 0
        shown = json.loads(capsys.readouterr().out)
        assert shown["snapshot"] == pin.name
    finally:
        project.state.chmod(0o700)
    after = project.selector.stat()
    assert (before.st_ino, before.st_mtime_ns) == (after.st_ino, after.st_mtime_ns)


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
def test_tracked_selector_accepts_equivalent_state_root_spelling(
    tmp_path, monkeypatch, capsys, variant
):
    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    if alias == normal:
        pytest.skip(f"filesystem does not expose the {variant} alias")
    upstream = root / "upstream"
    configure(upstream / "config", "ONE")
    _git(upstream, "init", "-q", "-b", "master")
    _git(upstream, "add", "config")
    _git(upstream, "commit", "-qm", "first")
    repo = root / "checkout"
    _git(root, "clone", "-q", str(upstream), str(repo))
    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    config = repo / "config"
    project = Project(config)
    pin = project.bind(repo=repo)
    selector_before = project.selector.read_bytes()
    assert selector_before == f"{pin}\n".encode()
    monkeypatch.setenv("XDG_STATE_HOME", str(alias))
    aliased = Project(config)
    assert aliased.selector.samefile(project.selector)
    assert aliased.selected().samefile(pin)
    assert aliased.current(force=True).samefile(pin)
    assert project.selector.read_bytes() == selector_before
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", str(config), "show"])
    assert main() == 0
    assert json.loads(capsys.readouterr().out)["snapshot"] == pin.name
    monkeypatch.setattr(
        sys, "argv", ["kontor_fleet", "--config-dir", str(config), "show", "--sync"]
    )
    assert main() == 0
    assert json.loads(capsys.readouterr().out)["snapshot"] == pin.name
    assert project.selector.read_bytes() == selector_before


def test_changed_selector_write_failure_is_not_treated_as_unchanged(tmp_path, monkeypatch):
    from kontor_fleet import tracking

    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    project = Project(configure(tmp_path / "one/configs", "ONE").resolve())
    pin = project.bind()
    original = project.selector.read_bytes()
    (project.config / "marker.yml").write_text("marker: second\n")
    project.state.chmod(0o500)
    try:
        with pytest.raises(OSError) as raised:
            project.current(force=True)
        assert not isinstance(raised.value, tracking.SelectionPublished)
        assert project.selector.read_bytes() == original
    finally:
        project.state.chmod(0o700)
    latest = project.current(force=True)
    assert latest != pin and project.selector.read_text().strip() == str(latest)


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
@pytest.mark.parametrize("bind_alias", [False, True])
def test_selector_accepts_equivalent_state_root_spelling_and_preserves_content(
    tmp_path, monkeypatch, capsys, variant, bind_alias
):
    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    if alias == normal:
        pytest.skip(f"filesystem does not expose the {variant} alias")
    bind_root = alias if bind_alias else normal
    other_root = normal if bind_alias else alias
    monkeypatch.setenv("XDG_STATE_HOME", str(bind_root))
    config = configure(root / "Work/config", "ONE").resolve()
    project = Project(config)
    pin = project.bind()
    selector_before = project.selector.read_bytes()
    assert selector_before == f"{pin}\n".encode()
    other_pin = other_root / pin.relative_to(bind_root)
    if not other_pin.samefile(pin):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    monkeypatch.setenv("XDG_STATE_HOME", str(other_root))
    aliased = Project(config)
    assert aliased.selector.samefile(project.selector)
    assert aliased.selected().samefile(pin)
    assert aliased.current(force=True).samefile(pin)
    assert project.selector.read_bytes() == selector_before
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", "--config-dir", str(config), "show"])
    assert main() == 0
    shown = json.loads(capsys.readouterr().out)
    assert shown["snapshot"] == pin.name
    monkeypatch.setattr(
        sys, "argv", ["kontor_fleet", "--config-dir", str(config), "show", "--sync"]
    )
    assert main() == 0
    assert json.loads(capsys.readouterr().out)["snapshot"] == pin.name
    assert project.selector.read_bytes() == selector_before


def test_selector_rejects_other_roots_altered_content_and_linked_paths(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "Work/config", "ONE").resolve())
    pin = project.bind()
    other = root / "Other/kontor/projects" / project.identity / "history" / pin.name
    other.parent.mkdir(parents=True)
    shutil.copytree(pin, other)
    project.selector.write_bytes(f"{other}\n".encode())
    project.selector.chmod(0o600)
    with pytest.raises(SelectionError, match="Invalid snapshot selector"):
        project.selected()
    project.selector.write_bytes(f"{pin}\n# altered\n".encode())
    project.selector.chmod(0o600)
    with pytest.raises(SelectionError):
        project.selected()
    project.selector.write_bytes(f"{pin} \n".encode())
    project.selector.chmod(0o600)
    with pytest.raises(SelectionError):
        project.selected()
    link_parent = root / "link-parent"
    link_parent.mkdir()
    link = link_parent / pin.name
    link.symlink_to(pin, target_is_directory=True)
    project.selector.write_bytes(f"{link}\n".encode())
    project.selector.chmod(0o600)
    with pytest.raises(SelectionError, match="Invalid snapshot selector"):
        project.selected()
    target = project.state / "other"
    project.selector.rename(target)
    target.write_bytes(f"{pin}\n".encode())
    target.chmod(0o600)
    project.selector.symlink_to(target)
    with pytest.raises(SelectionError):
        project.selected()
    with pytest.raises(SelectionError):
        project.current(force=True)
    assert project.selector.is_symlink()


def test_record_directory_flush_failure_reports_active_binding(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    root = tmp_path.resolve()
    old = Project(configure(root / "old", "ONE"))
    old.bind()
    new = Project(configure(root / "new", "ONE"))
    (new.config / "changed.yml").write_text("changed: true\n")
    real_fsync = os.fsync

    def fsync(fd):
        if stat.S_ISDIR(os.fstat(fd).st_mode):
            raise OSError(errno.EIO, "injected directory fsync failure")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(registration.os, "fsync", fsync)
        with pytest.raises(SelectionError, match="active.*bind"):
            new.bind(rebind=True)
    record = json.loads(new.record.read_text())
    assert record["config_dir"] == str(new.config)
    assert "pending_snapshot" in record
    assert new.selected() == new.retained(record["pending_snapshot"])
    assert new.bind() == new.selected()
    assert "pending_snapshot" not in json.loads(new.record.read_text())


def test_record_replace_failure_before_commit_is_not_reported_active(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    root = tmp_path.resolve()
    old = Project(configure(root / "old", "ONE"))
    old_pin = old.bind()
    original = old.record.read_bytes()
    new = Project(configure(root / "new", "ONE"))
    (new.config / "changed.yml").write_text("changed: true\n")
    real_replace = os.replace

    def replace(source, target):
        if Path(target).name == "source.json":
            raise OSError(errno.EIO, "injected replace failure")
        return real_replace(source, target)

    with monkeypatch.context() as local:
        local.setattr(registration.os, "replace", replace)
        with pytest.raises(OSError) as raised:
            new.bind(rebind=True)
    assert "active. Repeat the binding" not in str(raised.value)
    assert new.record.read_bytes() == original
    assert old.selected() == old_pin
    assert new.bind(rebind=True) == new.selected()


def test_home_expansion_and_default_state_root_require_absolute_home(
    tmp_path, monkeypatch, capsys
):
    from kontor_fleet.__main__ import _resolved_input
    from kontor_fleet.project import _state_root

    root = tmp_path.resolve()
    monkeypatch.chdir(root)
    monkeypatch.delenv("KONTOR_CONFIG_DIR", raising=False)
    for value in ("relative", "", None):
        if value is None:
            monkeypatch.delenv("HOME", raising=False)
        else:
            monkeypatch.setenv("HOME", value)
        monkeypatch.delenv("XDG_STATE_HOME", raising=False)
        for target in (Path("~"), Path("~/config")):
            with pytest.raises(ValueError, match="HOME must be an absolute path"):
                _resolved_input(target)
        with pytest.raises(SelectionError, match="HOME must be an absolute path"):
            _state_root()
        with pytest.raises(SelectionError, match="HOME must be an absolute path"):
            enrolled()
        monkeypatch.setattr(
            sys, "argv", ["kontor_fleet", "--config-dir", "~/config", "show"]
        )
        assert main() == 1
        captured = capsys.readouterr()
        assert "HOME must be an absolute path" in captured.err
        assert "Traceback" not in captured.err
        monkeypatch.setenv("KONTOR_CONFIG_DIR", "~/config")
        monkeypatch.setattr(sys, "argv", ["kontor_fleet", "show"])
        assert main() == 1
        captured = capsys.readouterr()
        assert "HOME must be an absolute path" in captured.err
        assert "Traceback" not in captured.err
        monkeypatch.delenv("KONTOR_CONFIG_DIR")

    home = root / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    assert _resolved_input(Path("~")) == home
    assert _resolved_input(Path("~/config")) == home / "config"
    assert _resolved_input(Path("./~/config")) == home / "config"
    (root / "~user/config").mkdir(parents=True)
    for refused in (Path("~user/config"), Path("./~user/config")):
        with pytest.raises(ValueError, match="home expansion"):
            _resolved_input(refused)
    for refused in ("~user/config", "./~user/config"):
        monkeypatch.setattr(
            sys, "argv", ["kontor_fleet", "--config-dir", refused, "show"]
        )
        assert main() == 1
        captured = capsys.readouterr()
        assert "home expansion" in captured.err
        assert "Traceback" not in captured.err


def test_show_override_on_second_project_is_read_only_until_sync(tmp_path, monkeypatch, capsys):
    state = (tmp_path / "state").resolve()
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    a_root = tmp_path.resolve() / "a"
    b_root = tmp_path.resolve() / "b"
    a_config = configure(a_root / "config", "ONE").resolve()
    b_config = configure(b_root / "config", "TWO").resolve()
    a = Project(a_config)
    a.bind()
    b = Project(b_config)
    pin = b.bind()
    record_before = b.record.read_bytes()
    selector_before = b.selector.read_bytes()
    history_before = sorted(p.name for p in b.history.iterdir())
    defaults = b.state / "defaults.json"
    defaults.write_text('{"schema_version": 1}\n')
    (b_config / "pending.yml").write_text("pending: true\n")

    monkeypatch.chdir(a_root)
    monkeypatch.setattr(
        sys, "argv", ["kontor_fleet", "--config-dir", str(b_config), "show"]
    )
    assert main() == 0
    shown = json.loads(capsys.readouterr().out)
    assert shown["snapshot"] == pin.name and shown["project"] == b.identity
    assert b.record.read_bytes() == record_before
    assert b.selector.read_bytes() == selector_before
    assert sorted(p.name for p in b.history.iterdir()) == history_before
    assert defaults.read_text() == '{"schema_version": 1}\n'

    monkeypatch.setattr(
        sys, "argv", ["kontor_fleet", "--config-dir", str(b_config), "show", "--sync"]
    )
    assert main() == 0
    refreshed = json.loads(capsys.readouterr().out)
    assert refreshed["snapshot"] != pin.name
    assert b.selected().name == refreshed["snapshot"]
    assert sorted(p.name for p in b.history.iterdir()) == sorted(history_before + [refreshed["snapshot"]])
    assert defaults.read_text() == '{"schema_version": 1}\n'


def test_registration_validation_errors_name_bad_record_and_validate_stays_pathless(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    project.bind()
    other = Project(configure(root / "two/configs", "TWO").resolve())
    other.bind()
    other_before = other.record.read_bytes()
    cases = (
        ("legacy_watch_config_dir", "relative/path", "Invalid legacy watcher configuration folder."),
        ("config_dir", str(project.config) + "\x00", "Project registration requires a canonical folder."),
        ("schema_version", 99, "Unsupported project registration schema_version."),
    )
    for field, value, message in cases:
        bad = dict(binding_record(project), **{field: value})
        with pytest.raises(SelectionError) as direct:
            registration.validate(bad)
        assert str(direct.value) == message
        assert str(project.record) not in str(direct.value)
        write_record(project, bad)
        with pytest.raises(SelectionError) as read:
            registration.read(project.record)
        text = str(read.value)
        assert text.startswith(f"Project record is invalid: {project.record}. ")
        assert message in text and text.endswith(".") and str(project.record) in text
        if field == "config_dir":
            assert "\x00" not in text
        with pytest.raises(SelectionError) as blocked:
            other.bind()
        assert str(project.record) in str(blocked.value) and message in str(blocked.value)
        assert other.record.read_bytes() == other_before
        write_record(project, binding_record(project))


def test_local_bind_repairs_invalid_legacy_note_with_named_validation_record(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    pin = project.bind()
    write_record(
        project,
        dict(binding_record(project), legacy_watch_config_dir="relative/path"),
    )
    with pytest.raises(SelectionError) as raised:
        enrolled()
    assert str(project.record) in str(raised.value)
    assert "Invalid legacy watcher configuration folder." in str(raised.value)
    assert project.bind() == pin
    repaired = json.loads(project.record.read_text())
    assert "legacy_watch_config_dir" not in repaired
    assert registration.read(project.record)["config_dir"] == str(project.config)


@pytest.mark.parametrize("surrogate", ["\ud800", "\udfff"])
@pytest.mark.parametrize("field", ["config_dir", "legacy_watch_config_dir"])
def test_registration_validate_and_write_reject_lone_surrogates(
    tmp_path, monkeypatch, surrogate, field
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    project.bind()
    original = project.record.read_bytes()
    bad = dict(binding_record(project))
    bad[field] = str(project.config) + surrogate
    with pytest.raises(SelectionError, match="invalid Unicode"):
        registration.validate(bad)
    with pytest.raises(SelectionError, match="invalid Unicode"):
        registration.write(project.record, bad)
    assert project.record.read_bytes() == original


def test_missing_explicit_state_root_is_named_and_never_created(
    tmp_path, monkeypatch, capsys
):
    from kontor_fleet.__main__ import _target
    from kontor_fleet.project import _state_root

    root = tmp_path.resolve()
    config = configure(root / "one/configs", "ONE").resolve()
    missing = root / "missing-state"
    monkeypatch.setenv("XDG_STATE_HOME", str(missing))
    monkeypatch.delenv("KONTOR_CONFIG_DIR", raising=False)
    monkeypatch.chdir(root)
    for action in (
        lambda: Project(config),
        lambda: Project(config, create_state=False),
        lambda: enrolled(),
        lambda: _target(config),
        lambda: _state_root(),
    ):
        with pytest.raises(SelectionError) as raised:
            action()
        message = str(raised.value)
        assert "Project state root is missing:" in message
        assert str(missing) in message
        assert not missing.exists()
    monkeypatch.setattr(
        sys,
        "argv",
        ["kontor_fleet", "--config-dir", str(config), "bind"],
    )
    assert main() == 1
    captured = capsys.readouterr()
    assert json.loads(captured.out) == {"status": "held", "operation": "bind"}
    assert "Project state root is missing:" in captured.err
    assert str(missing) in captured.err and "Traceback" not in captured.err
    assert not missing.exists()
    monkeypatch.setattr(
        sys,
        "argv",
        ["kontor_fleet", "--config-dir", str(config), "show"],
    )
    assert main() == 1
    captured = capsys.readouterr()
    held = json.loads(captured.out)
    assert held["status"] == "held" and held["operation"] == "show"
    assert "Project state root is missing:" in captured.err
    assert str(missing) in captured.err and "Traceback" not in captured.err
    assert not missing.exists()


@pytest.mark.parametrize("shape", ["not-directory", "unreadable", "traverse-only"])
@pytest.mark.parametrize("who", ["one-off", "registered"])
def test_explicit_state_root_shape_names_path(
    tmp_path, monkeypatch, capsys, shape, who
):
    from kontor_fleet.__main__ import _target
    from kontor_fleet.project import _state_root

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    config = configure(root / "Work/config", "ONE").resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    monkeypatch.delenv("KONTOR_CONFIG_DIR", raising=False)
    if who == "registered":
        Project(config).bind()
    if shape == "not-directory":
        target = root / "state-file"
        target.write_text("not a directory")
    else:
        target = state
    monkeypatch.setenv("XDG_STATE_HOME", str(target))
    mode = {"unreadable": 0, "traverse-only": 0o100}.get(shape)
    expected = (
        "Project state root is not a directory:"
        if shape == "not-directory"
        else "Project state root cannot be read:"
    )
    try:
        if mode is not None:
            state.chmod(mode)
        with pytest.raises(SelectionError, match=expected) as raised:
            _state_root()
        assert str(target) in str(raised.value)
        with pytest.raises(SelectionError, match=expected) as raised:
            Project(config, create_state=False)
        assert str(target) in str(raised.value)
        monkeypatch.setattr(
            sys, "argv", ["kontor_fleet", "--config-dir", str(config), "show"]
        )
        assert main() == 1
        captured = capsys.readouterr()
        assert json.loads(captured.out)["status"] == "held"
        assert expected in captured.err and str(target) in captured.err
        assert "Traceback" not in captured.err
    finally:
        if mode is not None:
            state.chmod(0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    if who == "one-off":
        assert _target(config) == (None, False, config)
    else:
        assert _target(config)[0] is not None


def test_default_state_root_is_created_on_bind_when_xdg_is_unset(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    home = root / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.delenv("XDG_STATE_HOME", raising=False)
    config = configure(root / "config", "ONE").resolve()
    project = Project(config)
    pin = project.bind()
    assert project.state == home / ".local/state/kontor/projects" / project.identity
    assert project.record.is_file() and pin.is_dir()


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
def test_state_exclusion_uses_physical_state_root_for_bind_and_rebind(
    tmp_path, monkeypatch, capsys, variant
):
    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    config = configure(root / "Work/config", "ONE")
    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    project = Project(config)
    pin = project.bind()
    record = project.record.read_bytes()
    selector = project.selector.read_bytes()
    history = sorted(p.name for p in project.history.iterdir())
    monkeypatch.setenv("XDG_STATE_HOME", str(alias))
    with pytest.raises(SelectionError, match="Keep project state outside the configuration"):
        Project(pin, create_state=False)
    with pytest.raises(SelectionError, match="Keep project state outside the configuration"):
        Project(pin).bind(rebind=True)
    monkeypatch.setattr(
        sys,
        "argv",
        ["kontor_fleet", "--config-dir", str(pin), "bind", "--rebind"],
    )
    assert main() == 1
    captured = capsys.readouterr()
    assert json.loads(captured.out)["status"] == "held"
    assert "Keep project state outside the configuration" in captured.err
    assert project.record.read_bytes() == record
    assert project.selector.read_bytes() == selector
    assert sorted(p.name for p in project.history.iterdir()) == history


@pytest.mark.parametrize("variant", ["leaf", "volume", "composed", "decomposed"])
def test_state_inside_configuration_refused_across_state_spelling(
    tmp_path, monkeypatch, variant
):
    root = tmp_path.resolve()
    normal, alias = _legacy_alias(root, variant)
    state = normal / "State"
    state.mkdir()
    typed = alias / "State"
    if not typed.exists() or not typed.samefile(state):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    monkeypatch.setenv("XDG_STATE_HOME", str(typed))
    with pytest.raises(SelectionError, match="Keep project state outside the configuration"):
        Project(normal)
    assert not (state / "kontor").exists()


@pytest.mark.parametrize("operation", ["repeat", "sync"])
def test_selector_directory_flush_failure_on_repeat_and_sync_is_active_and_retries(
    tmp_path, monkeypatch, capsys, operation
):
    from kontor_fleet import tracking

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    old = project.bind()
    (project.config / "marker.yml").write_text("marker: second\n")
    real_fsync = os.fsync
    fired = False

    def fail_directory_flush(fd):
        nonlocal fired
        if (
            not fired
            and stat.S_ISDIR(os.fstat(fd).st_mode)
            and project.selector.exists()
            and project.selector.read_text().strip() != str(old)
        ):
            fired = True
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    argv = (
        ["kontor_fleet", "--config-dir", str(project.config), "bind"]
        if operation == "repeat"
        else ["kontor_fleet", "--config-dir", str(project.config), "show", "--sync"]
    )
    monkeypatch.setattr(sys, "argv", argv)
    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_directory_flush)
        assert main() == 1
    assert fired
    captured = capsys.readouterr()
    assert json.loads(captured.out)["status"] == "held"
    if operation == "repeat":
        assert "is active" in captured.err
        assert "Repeat the binding command" in captured.err
    else:
        assert "selector" in captured.err and "confirm" in captured.err
        assert "Repeat the binding command" not in captured.err
    current = project.selected()
    assert current != old and project.selector.read_text().strip() == str(current)

    calls = []

    def spy_fsync(fd):
        calls.append(stat.S_ISDIR(os.fstat(fd).st_mode))
        return real_fsync(fd)

    monkeypatch.setattr(sys, "argv", argv)
    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", spy_fsync)
        assert main() == 0
    capsys.readouterr()
    assert calls == ([True] if os.name == "posix" else [])
    assert project.selected() == current
    assert project.selector.read_text().strip() == str(current)


def test_write_selection_directory_flush_failure_raises_selection_published(
    tmp_path, monkeypatch
):
    from kontor_fleet import tracking

    selector = tmp_path / "state/selected"
    pin = tmp_path / "history" / ("a" * 64)
    real_fsync = os.fsync
    fired = False

    def fail_directory_flush(fd):
        nonlocal fired
        if not fired and stat.S_ISDIR(os.fstat(fd).st_mode):
            fired = True
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_directory_flush)
        with pytest.raises(tracking.SelectionPublished) as raised:
            tracking.write_selection(selector, pin)
    assert fired
    assert "selector" in str(raised.value) and "confirm" in str(raised.value)
    assert "Repeat the binding command" not in str(raised.value)
    assert selector.read_text() == f"{pin}\n"


@pytest.mark.parametrize("step", ["fileflush", "rename"])
def test_selector_failure_before_replace_keeps_old_selection(
    tmp_path, monkeypatch, step
):
    from kontor_fleet import tracking

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    old = project.bind()
    (project.config / "marker.yml").write_text("marker: second\n")
    real_fsync, real_replace = os.fsync, os.replace

    def fail_file_flush(fd):
        if stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError(errno.EIO, "injected selector file flush")
        return real_fsync(fd)

    def fail_rename(source, target):
        if Path(target).name == "selected":
            raise OSError(errno.EIO, "injected selector rename")
        return real_replace(source, target)

    with monkeypatch.context() as local:
        if step == "fileflush":
            local.setattr(tracking.os, "fsync", fail_file_flush)
        else:
            local.setattr(tracking.os, "replace", fail_rename)
        with pytest.raises(OSError) as raised:
            project.current()
    assert "injected selector" in str(raised.value)
    assert not isinstance(raised.value, tracking.SelectionPublished)
    assert project.selector.read_text().strip() == str(old)
    latest = project.current()
    assert latest != old
    assert project.selector.read_text().strip() == str(latest)


@pytest.mark.parametrize("upgrade", [False, True])
def test_tracked_bind_record_flush_failure_after_replace_reports_active(
    tmp_path, monkeypatch, upgrade
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    upstream = root / "upstream"
    upstream.mkdir()
    configure(upstream / "config", "ONE")
    _git(upstream, "init", "-q", "-b", "master")
    _git(upstream, "add", "config")
    _git(upstream, "commit", "-qm", "first")
    repo = root / "checkout"
    _git(root, "clone", "-q", str(upstream), str(repo))
    project = Project(repo / "config")
    if upgrade:
        project.bind(repo=repo)
        legacy = json.loads(project.record.read_text())
        legacy.pop("schema_version")
        write_record(project, legacy)
    real_fsync = os.fsync
    fired = False

    def fail_record_directory_flush(fd):
        nonlocal fired
        if (
            not fired
            and stat.S_ISDIR(os.fstat(fd).st_mode)
            and project.record.exists()
        ):
            fired = True
            raise OSError(errno.EIO, "injected record directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(registration.os, "fsync", fail_record_directory_flush)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind(repo=repo)
    assert fired
    record = json.loads(project.record.read_text())
    assert record["schema_version"] == 1 and record["source"] == "tracked"
    pin = project.bind(repo=repo)
    assert project.selected() == pin


def test_pending_publication_selector_flush_is_active_and_retries_once(
    tmp_path, monkeypatch
):
    from kontor_fleet import tracking

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    original_write = tracking.write_selection

    def fail_initial(*args):
        raise OSError(errno.EIO, "injected mirror failure")

    with monkeypatch.context() as local:
        local.setattr(tracking, "write_selection", fail_initial)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind()
    assert "pending_snapshot" in json.loads(project.record.read_text())
    committed = project.selected()
    assert not project.selector.exists()

    real_fsync = os.fsync
    fired = False

    def fail_directory_flush(fd):
        nonlocal fired
        if (
            not fired
            and stat.S_ISDIR(os.fstat(fd).st_mode)
            and project.selector.exists()
        ):
            fired = True
            raise OSError(errno.EIO, "injected pending selector directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_directory_flush)
        with pytest.raises(tracking.SelectionPublished) as raised:
            project.current(force=True)
    assert fired
    assert "Repeat the binding command" not in str(raised.value)
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert project.selected() == committed
    assert project.selector.read_text().strip() == str(committed)

    writes, calls = [], []

    def spy_write(target, path):
        writes.append(path)
        return original_write(target, path)

    def spy_fsync(fd):
        calls.append(stat.S_ISDIR(os.fstat(fd).st_mode))
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking, "write_selection", spy_write)
        local.setattr(tracking.os, "fsync", spy_fsync)
        assert project.current(force=True) == committed
    assert writes == [committed]
    if os.name == "posix":
        assert calls[0] is True and calls.count(False) == 1
        assert calls.count(True) >= 1
    else:
        assert calls == [False]
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert project.selector.read_text().strip() == str(committed)


def test_pending_publication_record_flush_failure_is_reported_active(
    tmp_path, monkeypatch
):
    from kontor_fleet import tracking

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = Project(configure(root / "one/configs", "ONE").resolve())
    with monkeypatch.context() as local:
        local.setattr(
            tracking,
            "write_selection",
            lambda *args: (_ for _ in ()).throw(OSError("injected mirror failure")),
        )
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind()
    assert "pending_snapshot" in json.loads(project.record.read_text())
    committed = project.selected()
    real_fsync = os.fsync

    def fail_record_directory_flush(fd):
        if (
            stat.S_ISDIR(os.fstat(fd).st_mode)
            and project.selector.exists()
            and "pending_snapshot" not in project.record.read_text()
        ):
            raise OSError(errno.EIO, "injected pending record directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(registration.os, "fsync", fail_record_directory_flush)
        with pytest.raises(SelectionError, match="active.*selector") as raised:
            project.current(force=True)
    assert "Repeat the binding command" not in str(raised.value)
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert project.selected() == committed
    assert project.selector.read_text().strip() == str(committed)


def test_tracked_bind_selector_publication_failure_is_active_without_rollback(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    upstream = root / "upstream"
    upstream.mkdir()
    config = configure(upstream / "config", "ONE")
    _git(upstream, "init", "-q", "-b", "master")
    _git(upstream, "add", "config")
    _git(upstream, "commit", "-qm", "first")
    repo = root / "checkout"
    _git(root, "clone", "-q", str(upstream), str(repo))
    project = Project(repo / "config")
    first = project.bind(repo=repo)
    legacy = json.loads(project.record.read_text())
    legacy.pop("schema_version")
    write_record(project, legacy)
    (config / "orchestration/fleet.yml").write_text(
        (config / "orchestration/fleet.yml").read_text() + "\n# second\n"
    )
    _git(upstream, "commit", "-qam", "second")
    real_fsync = os.fsync
    fired = False

    def fail_selector_directory_flush(fd):
        nonlocal fired
        if (
            not fired
            and stat.S_ISDIR(os.fstat(fd).st_mode)
            and project.selector.exists()
            and project.selector.read_text().strip() != str(first)
        ):
            fired = True
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    from kontor_fleet import tracking

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_selector_directory_flush)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind(repo=repo)
    assert fired
    record = json.loads(project.record.read_text())
    assert record["schema_version"] == 1
    latest = project.selected()
    assert latest != first
    assert project.selector.read_text().strip() == str(latest)
    assert project.bind(repo=repo) == latest


def _git(path, *args):
    return subprocess.check_output(
        [
            "git", "-C", str(path), "-c", "user.name=Test",
            "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false",
            *args,
        ],
        text=True,
    ).strip()


def test_interrupted_publication_keeps_retained_snapshots_and_second_project(
    tmp_path, monkeypatch
):
    from kontor_fleet import tracking

    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    a_ws, a_config = _workspace_config(root / "a", "A")
    b_ws, b_config = _workspace_config(root / "b", "B")
    old = Project(a_config)
    old_pin = old.bind()
    other = Project(b_config)
    other_pin = other.bind()
    moved_ws, moved_config = _workspace_config(root / "moved", "A")
    (moved_config / "pending.yml").write_text("pending: true\n")
    moved = Project(moved_config)
    with monkeypatch.context() as local:
        local.setattr(tracking, "write_selection", lambda *args: (_ for _ in ()).throw(OSError()))
        with pytest.raises(SelectionError, match="active.*bind"):
            moved.bind(rebind=True)
    assert "pending_snapshot" in json.loads(moved.record.read_text())
    assert moved.retained(old_pin.name) == old_pin
    monkeypatch.chdir(moved_ws)
    assert enrolled() == moved_config
    committed = moved.selected()
    assert committed != old_pin
    assert moved.bind() == committed and moved.selected() == committed
    assert "pending_snapshot" not in json.loads(moved.record.read_text())
    monkeypatch.chdir(b_ws)
    assert enrolled() == b_config and other.selected() == other_pin
    assert other.retained(other_pin.name) == other_pin


@pytest.mark.parametrize("variant", ["normal", "case", "volume", "composed", "decomposed"])
def test_explicit_snapshot_uses_registered_pin_spelling(tmp_path, monkeypatch, variant):
    """An explicit saved snapshot must reach consumers as the owner's exact pin."""
    from kontor_fleet.__main__ import _target

    root, alias = _state_alias(tmp_path.resolve(), variant)
    monkeypatch.setenv("XDG_STATE_HOME", str(alias))
    project = Project(configure(tmp_path.resolve() / "config", "ONE"))
    prior = project.bind()
    with (project.config / "orchestration/fleet.yml").open("a") as stream:
        stream.write("\n# revised policy\n")
    current = project.current(force=True)
    assert current != prior
    selector = project.selector.read_bytes()
    record = project.record.read_bytes()
    for pin in (prior, current):
        for explicit in (pin, root / pin.relative_to(alias)):
            owner, own, path = _target(explicit)
            assert not own and owner.identity == project.identity
            assert path == pin == owner.retained(pin.name)
            assert path.parent == owner.history
    assert project.selected() == current
    assert project.selector.read_bytes() == selector
    assert project.record.read_bytes() == record


@pytest.mark.parametrize("variant", ["normal", "case", "volume", "composed", "decomposed"])
def test_snapshot_owner_matches_equivalent_spelling_and_refuses_foreign_or_linked_root(
    tmp_path, monkeypatch, variant
):
    from kontor_fleet.__main__ import _target

    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    config = configure(root / "Work/config", "ONE").resolve()
    project = Project(config)
    prior = project.bind()
    with (config / "orchestration/fleet.yml").open("a") as stream:
        stream.write("\n# changed settings\n")
    current = project.current(force=True)
    assert current != prior
    record = project.record.read_bytes()
    selector = project.selector.read_bytes()
    typed_alias = alias / prior.relative_to(normal) if alias != normal else prior

    for spelling in (normal, alias):
        monkeypatch.setenv("XDG_STATE_HOME", str(spelling))
        expected = Project(config).retained(prior.name)
        assert expected.samefile(prior)
        for explicit in {prior, typed_alias}:
            if not explicit.exists() or not explicit.samefile(prior):
                continue
            owner = Project.snapshot_owner(explicit)
            assert owner is not None and owner.identity == project.identity
            assert owner.retained(prior.name) == expected
            scanned, own, path = _target(explicit)
            assert not own and scanned.identity == project.identity
            assert path == expected and path.samefile(prior)
        assert Project(config).selected().samefile(current)
        assert project.selector.read_bytes() == selector
        assert project.record.read_bytes() == record

    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    expected = Project(config).retained(prior.name)
    foreign = root / "foreign-state"
    shutil.copytree(normal, foreign)
    foreign_snapshot = foreign / prior.relative_to(normal)
    assert Project.snapshot_owner(foreign_snapshot) is None
    scanned, own, path = _target(foreign_snapshot)
    assert scanned is None and not own and path == foreign_snapshot
    linked = root / "snapshot-link"
    linked.symlink_to(prior, target_is_directory=True)
    with pytest.raises(SelectionError):
        _target(linked)
    mounted = root / "state-mount"
    mounted.symlink_to(normal, target_is_directory=True)
    with pytest.raises(SelectionError):
        Project.snapshot_owner(mounted / prior.relative_to(normal))
    with pytest.raises(SelectionError):
        _target(mounted / prior.relative_to(normal))
    traversal = prior.parent / ".." / "history" / prior.name
    with pytest.raises(SelectionError):
        Project.snapshot_owner(traversal)
    with pytest.raises(SelectionError):
        _target(traversal)
    linked_history = project.history / ("f" * 64)
    linked_history.symlink_to(prior, target_is_directory=True)
    with pytest.raises(SelectionError):
        Project.snapshot_owner(linked_history)
    assert Project.snapshot_owner(prior) is not None
    assert project.selector.read_bytes() == selector
    assert project.record.read_bytes() == record


def test_snapshot_owner_refuses_a_swapped_state_root(tmp_path, monkeypatch):
    from kontor_fleet.__main__ import _target

    root = tmp_path.resolve()
    state = root / "State"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "Work/config", "ONE").resolve()
    project = Project(config)
    pin = project.bind()
    selector = project.selector.read_bytes()
    record = project.record.read_bytes()
    real = root / "real-state"
    state.rename(real)
    state.symlink_to(real, target_is_directory=True)
    with pytest.raises(SelectionError):
        Project.snapshot_owner(pin)
    with pytest.raises(SelectionError):
        _target(pin)
    assert project.selector.read_bytes() == selector
    assert project.record.read_bytes() == record

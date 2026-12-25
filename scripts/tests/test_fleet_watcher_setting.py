"""Watcher setting, host-field and target-folder behavior for fleet commands."""

from __future__ import annotations

import json
import shutil

import pytest

from test_fleet_commands import (
    BINDING,
    dispatch,
    inputs,
    invoke,
    watcher,
    world,  # noqa: F401 - pytest fixture
    write_watcher,
)


def test_chosen_folder_has_no_project_watcher(
    world, monkeypatch, capsys, tmp_path
):
    _, folder, machine, pin = world
    chosen = tmp_path / "chosen"
    shutil.copytree(folder, chosen)
    write_watcher(chosen, label="example.chosen", schema="example/chosen@1")
    assignment, placement = inputs(tmp_path)
    seen = []

    def deliver(selected, *args, **kwargs):
        seen.append(kwargs)
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0 and json.loads(out)["config_dir"] == str(chosen)
    assert not seen[-1]["supervise"] and seen[-1]["watch_grant"] is None
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0 and not seen[-1]["supervise"] and seen[-1]["watch_grant"] is None
    machine_recover = []
    monkeypatch.setattr(watcher.Watcher, "recover", lambda *args: machine_recover.append(args) or [])
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "recover", "--digest", "a" * 64,
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "The project settings name no watcher label." in err
    assert not machine_recover


def test_other_configuration_directory_is_override_but_unsafe_state_refuses(
    world, monkeypatch, capsys, tmp_path
):
    from kontor_fleet.project import OtherConfiguration, Project, SelectionError

    _, folder, machine, pin = world
    assert issubclass(OtherConfiguration, SelectionError)
    copied = tmp_path / "copy"
    shutil.copytree(folder, copied)
    with pytest.raises(OtherConfiguration):
        Project(copied)._profile()
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(copied), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["source"] == "override" and machine.selected() == pin
    machine.state.chmod(0o755)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(folder), "show")
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "Expected private project state." in err

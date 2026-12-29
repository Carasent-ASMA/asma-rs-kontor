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
    route,
    world,  # noqa: F401 - pytest fixture
    write_watcher,
)
from kontor_fleet import direct, guidance, watcher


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


def test_supervise_warns_when_no_watcher_is_named(world, monkeypatch, capsys, tmp_path):
    _, folder, machine, _ = world
    write_watcher(folder)
    pin = machine.current(force=True)
    assignment, placement = inputs(tmp_path)
    seen = []

    def deliver(*args, **kwargs):
        seen.append(kwargs)
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement), "--supervise",
    )
    assert code == 0
    assert json.loads(out) == {
        "status": "accepted", "snapshot": pin.name, "config_dir": str(pin),
    }
    assert seen[-1]["supervise"] and seen[-1]["watch_grant"] is None
    assert err.strip().splitlines() == [
        "Warning: no watcher is named in direct_delivery.watcher; "
        "dispatch continues without supervision."
    ]
    assert str(folder) not in err and str(pin) not in err
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement), "--no-supervise",
    )
    assert code == 0 and err == ""


@pytest.mark.parametrize("flags", [[], ["--supervise"]])
def test_supervise_warns_when_no_grant_is_installed(
    world, monkeypatch, capsys, tmp_path, flags
):
    _, folder, machine, _ = world
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    write_watcher(folder, label="example.watcher")
    pin = machine.current(force=True)
    assignment, placement = inputs(tmp_path)
    seen = []

    def deliver(selected, *args, **kwargs):
        seen.append(kwargs.get("watch_grant")(selected, BINDING) if kwargs.get("watch_grant") else None)
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement), *flags,
    )
    assert code == 0
    assert json.loads(out) == {
        "status": "accepted", "snapshot": pin.name, "config_dir": str(pin),
    }
    assert seen == [None]
    assert err.strip().splitlines() == [
        "Warning: no grant is installed; dispatch continues without supervision."
    ]
    assert str(folder) not in err and str(pin) not in err


@pytest.mark.parametrize(
    "reason, schema_hint",
    [(watcher.GRANT_FORMAT, True), (watcher.GRANT_FOLDER, False)],
)
def test_supervise_warns_when_installed_grant_does_not_fit(
    world, monkeypatch, capsys, tmp_path, reason, schema_hint
):
    _, folder, machine, _ = world
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    pin = machine.current(force=True)
    assignment, placement = inputs(tmp_path)

    def deliver(selected, *args, **kwargs):
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    monkeypatch.setattr(watcher.Watcher, "registration", lambda *args, **kwargs: None)
    monkeypatch.setattr(watcher.Watcher, "unwatched_reason", lambda *args, **kwargs: reason)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0 and json.loads(out)["snapshot"] == pin.name
    assert err.strip().splitlines() == [
        f"Warning: {reason}; dispatch continues without supervision."
    ]
    assert ("direct_delivery.watcher.schema" in err) is schema_hint
    assert str(folder) not in err and str(pin) not in err


def test_machine_resolve_refuses_selection_change_without_policy_change(
    world, monkeypatch, capsys, tmp_path
):
    _, folder, machine, _ = world
    write_watcher(folder, label="example.watcher")
    pin = machine.current(force=True)
    host = folder / "host.yml"
    tooling = folder / "orchestration/tooling.yml"
    assignment, _ = inputs(tmp_path)

    def prepare(*args, preview):
        assert preview is True
        tooling.write_bytes(tooling.read_bytes() + b"# changed during guidance\n")
        return {"brief": "Check tests"}

    monkeypatch.setattr(direct, "resolve_direct", lambda *args, **kwargs: route(pin, host))
    monkeypatch.setattr(guidance, "prepare", prepare)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "resolve",
        "--binding-key", BINDING, "--host-file", str(host),
        "--assignment", str(assignment),
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert err.strip() == "selected config changed during guidance"
    assert str(folder) not in err and str(pin) not in err
    assert machine.selected() == pin


def test_chosen_folder_result_refuses_pin(world, monkeypatch, capsys, tmp_path):
    _, folder, machine, pin = world
    chosen = tmp_path / "chosen"
    shutil.copytree(folder, chosen)
    outcome = tmp_path / "result.json"
    outcome.write_text("{}")
    recorded = []
    monkeypatch.setattr(
        guidance, "record",
        lambda where, result: recorded.append((where, result)) or {"status": "recorded"},
    )
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "result",
        "--result", str(outcome), "--pin", "a" * 40,
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert err.strip() == "A chosen folder has no retained snapshots."
    assert recorded == [] and machine.selected() == pin


def test_explicit_label_refusal_uses_true_watcher_reason(
    world, monkeypatch, capsys, tmp_path
):
    _, folder, machine, _ = world
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    write_watcher(folder, label="example.watcher")
    pin = machine.current(force=True)
    assignment, placement = inputs(tmp_path)

    def deliver(selected, *args, **kwargs):
        assert kwargs.get("watch_grant")(selected, BINDING) is None
        raise dispatch.DispatchError("Missing watcher grant or verified parent.")

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement), "--label", "example.watcher",
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert err.strip() == "No grant is installed. Nothing was started."
    assert str(folder) not in err and str(pin) not in err


def test_recover_without_grant_answers_no_grant_installed(
    world, monkeypatch, capsys, tmp_path
):
    _, folder, _, _ = world
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "recover",
        "--digest", "a" * 64,
    )
    assert code == 1
    assert json.loads(out) == {"status": "held", "operation": "recover"}
    assert err.strip() == "No grant is installed."
    assert str(folder) not in err

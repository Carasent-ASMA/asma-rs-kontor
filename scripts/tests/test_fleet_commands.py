"""Thin-layer parity for the six agent-work commands on synthetic projects."""

from __future__ import annotations

import hashlib
import json
import shutil
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import direct, dispatch, guidance, tracking, watcher  # noqa: E402
from kontor_fleet.__main__ import main  # noqa: E402
from kontor_fleet.project import Project  # noqa: E402
from test_fleet_project import configure  # noqa: E402

BINDING = "team/example/make"


def git(path, *args):
    return subprocess.check_output(
        [
            "git", "-C", str(path), "-c", "user.name=Test",
            "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false",
            *args,
        ], text=True,
    ).strip()


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def write_host(folder: Path, *, extra=None):
    host = {"schema_version": 1, "launchd": {"labels": {"daemon": "example.daemon"}}}
    host.update(extra or {})
    (folder / "host.yml").write_text(yaml.safe_dump(host))


def write_watcher(folder: Path, *, label=None, schema=None):
    path = folder / "orchestration/tooling.yml"
    tooling = yaml.safe_load(path.read_text()) if path.exists() else {}
    direct_delivery = tooling.setdefault("direct_delivery", {})
    named = {key: value for key, value in (("label", label), ("schema", schema)) if value is not None}
    if named:
        direct_delivery["watcher"] = named
    else:
        direct_delivery.pop("watcher", None)
    path.write_text(yaml.safe_dump(tooling))


def inputs(root: Path) -> tuple[Path, Path]:
    assignment = root / "assignment.json"
    placement = root / "placement.json"
    assignment.write_text("{}")
    placement.write_text("{}")
    return assignment, placement


def route(pin: Path, host: Path) -> dict:
    now = datetime.now(timezone.utc).replace(microsecond=0)
    window = {
        "observed_at": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "valid_until": (now + timedelta(seconds=direct.MAX_AGE)).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        ),
    }
    body = {"selected_validity": window}
    return {
        "policy_hash": sha((pin / "orchestration/fleet.yml").read_bytes()),
        "host_hash": sha(host.read_bytes()),
        "receipt": {"status": 200, "body": body},
        "proposal_only": True,
        "binding_key": BINDING,
        "provider": "example",
        "model": "example/model",
        "effort": None,
    }


def invoke(monkeypatch, capsys, *args):
    monkeypatch.setattr(sys, "argv", ["kontor_fleet", *args])
    code = main()
    captured = capsys.readouterr()
    return code, captured.out, captured.err


@pytest.fixture
def world(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    folder = configure(tmp_path / "one/configs", "ONE").resolve()
    write_host(folder)
    machine = Project(folder)
    pin = machine.bind()
    return tmp_path, folder, machine, pin


def test_override_show_and_dispatch_never_move_the_machine_selection(world, monkeypatch, capsys):
    tmp_path, folder, machine, pin = world
    chosen = tmp_path / "chosen"
    shutil.copytree(folder, chosen)
    fleet = chosen / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# chosen\n")
    history = sorted(machine.history.iterdir())
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(chosen), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["source"] == "override" and shown["config_dir"] == str(chosen)
    assert shown["policy_hash"] == sha(fleet.read_bytes())
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history

    assignment, placement = inputs(tmp_path)
    seen = []

    def observe(selected, *args, **kwargs):
        seen.append((selected, kwargs))
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", observe)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "dispatch", "--observe",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0 and json.loads(out)["config_dir"] == str(chosen)
    assert seen[0][0] == chosen and seen[0][1]["observe"] and not seen[0][1]["supervise"]
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history

    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0 and json.loads(out)["config_dir"] == str(chosen)
    assert seen[1][0] == chosen and not seen[1][1]["observe"] and not seen[1][1]["supervise"]
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history

    recorded = []
    monkeypatch.setattr(guidance, "record", lambda where, result: recorded.append(where) or {"status": "recorded"})
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "result",
        "--result", str(assignment),
    )
    assert code == 0 and recorded == [chosen]
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history


def test_machine_show_promotes_an_edit_like_the_thin_layer(world, monkeypatch, capsys):
    _, folder, machine, old = world
    fleet = folder / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# machine edit\n")
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(folder), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["source"] == "local" and shown["config_dir"] == str(machine.selected())
    assert shown["config_dir"] != str(old)
    assert shown["policy_hash"] == sha((machine.selected() / "orchestration/fleet.yml").read_bytes())


def test_resolve_assignment_prepares_guidance_and_rechecks_host_and_policy(world, monkeypatch, capsys):
    tmp_path, folder, machine, pin = world
    chosen = tmp_path / "chosen"
    shutil.copytree(folder, chosen)
    host = chosen / "host.yml"
    assignment, _ = inputs(tmp_path)
    fleet = chosen / "orchestration/fleet.yml"
    calls = []

    def prepare(selected, proposal, assignment_path):
        calls.append((selected, assignment_path))
        return {"brief": "Check tests"}

    monkeypatch.setattr(direct, "resolve_direct", lambda *args, **kwargs: route(chosen, host))
    monkeypatch.setattr(guidance, "prepare", prepare)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "resolve",
        "--binding-key", BINDING, "--host-file", str(host), "--assignment", str(assignment),
    )
    assert code == 0
    result = json.loads(out)
    assert result["config_dir"] == str(chosen) and result["source"] == "override"
    assert result["policy_hash"] == sha(fleet.read_bytes())
    assert result["guidance"] == {"brief": "Check tests"}
    assert calls == [(chosen, assignment)]
    assert machine.selected() == pin

    def edit_fleet(*args):
        fleet.write_bytes(fleet.read_bytes() + b"# edited during guidance\n")
        return {"brief": "Check tests"}

    monkeypatch.setattr(guidance, "prepare", edit_fleet)
    monkeypatch.setattr(direct, "resolve_direct", lambda *args, **kwargs: route(chosen, host))
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "resolve",
        "--binding-key", BINDING, "--host-file", str(host), "--assignment", str(assignment),
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "selected policy changed during guidance" in err
    assert machine.selected() == pin

    def edit_host(*args):
        host.write_bytes(host.read_bytes() + b"# changed host\n")
        return {"brief": "Check tests"}

    monkeypatch.setattr(guidance, "prepare", edit_host)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "resolve",
        "--binding-key", BINDING, "--host-file", str(host), "--assignment", str(assignment),
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert err.strip() == "selected host changed during guidance" and str(host) not in err


def test_dispatch_label_precedence_supervise_defaults_and_observe(world, monkeypatch, capsys):
    tmp_path, folder, machine, pin = world
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    pin = machine.current(force=True)
    assignment, placement = inputs(tmp_path)
    seen = []

    def deliver(selected, host, binding, assignment_path, placement_path, *args, **kwargs):
        record = dict(selected=selected, host=host, binding=binding, **kwargs)
        if kwargs.get("watch_grant") is not None:
            record["grant"] = kwargs["watch_grant"](selected, binding)
        seen.append(record)
        return {"status": "accepted"}

    def register(self, selected, binding, host=None, **kwargs):
        return f"{self.standing.label}:{self.schema}"

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    monkeypatch.setattr(watcher.Watcher, "registration", register)
    base = [
        "--config-dir", str(folder), "dispatch", "--binding-key", BINDING,
        "--host-file", str(folder / "host.yml"), "--assignment", str(assignment),
        "--placement", str(placement),
    ]
    code, out, _ = invoke(monkeypatch, capsys, *base)
    assert code == 0
    first = seen[-1]
    assert first["supervise"] and not first["require_watch"]
    assert first["grant"] == "example.watcher:example/grant@1"
    assert first["side_work"] is False
    assert json.loads(out)["config_dir"] == str(pin) and json.loads(out)["snapshot"] == pin.name

    code, _, _ = invoke(monkeypatch, capsys, *base, "--side-work")
    assert code == 0 and seen[-1]["side_work"] is True
    code, _, _ = invoke(monkeypatch, capsys, *base, "--no-supervise")
    assert code == 0 and not seen[-1]["supervise"] and seen[-1]["watch_grant"] is None
    code, _, _ = invoke(monkeypatch, capsys, *base, "--supervise")
    assert code == 0 and seen[-1]["supervise"] and seen[-1]["grant"].startswith("example.watcher:")
    code, _, _ = invoke(monkeypatch, capsys, *base, "--label", "example.explicit")
    assert code == 0 and seen[-1]["require_watch"]
    assert seen[-1]["grant"] == "example.explicit:example/grant@1"

    write_watcher(folder)
    pin = machine.current(force=True)
    code, _, _ = invoke(monkeypatch, capsys, *base)
    assert code == 0 and not seen[-1]["supervise"] and seen[-1]["watch_grant"] is None
    code, _, _ = invoke(monkeypatch, capsys, *base, "--supervise")
    assert code == 0 and seen[-1]["supervise"] and seen[-1]["watch_grant"] is None

    fleet = folder / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# unselected\n")
    history = sorted(machine.history.iterdir())
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch", "--observe",
        "--binding-key", BINDING, "--host-file", str(folder / "host.yml"),
        "--assignment", str(assignment), "--placement", str(placement),
        "--label", "example.explicit",
    )
    assert code == 0
    observed = seen[-1]
    assert observed["selected"] == pin and observed["observe"] and not observed["supervise"]
    assert not observed["require_watch"] and observed["watch_grant"] is None
    assert json.loads(out)["snapshot"] == pin.name
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history


def test_result_recover_and_authorize_use_the_saved_snapshot(world, monkeypatch, capsys, tmp_path):
    _, folder, machine, pin = world
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    fleet = folder / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# unselected\n")
    history = sorted(machine.history.iterdir())
    outcome = tmp_path / "result.json"
    outcome.write_text("{}")
    recorded = []

    def record_path(selected, result):
        recorded.append((selected, result))
        return {"status": "recorded"}

    monkeypatch.setattr(guidance, "record", record_path)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "result", "--result", str(outcome),
    )
    assert code == 0 and json.loads(out) == {"status": "recorded"}
    assert recorded == [(pin, outcome)]
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history

    recovered = []

    def recover(self, selected, digest):
        recovered.append((self.standing.label, self.schema, selected, digest))
        return [{"status": "ok"}]

    monkeypatch.setattr(watcher.Watcher, "recover", recover)
    digest = "a" * 64
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "recover", "--digest", digest,
    )
    assert code == 0 and json.loads(out) == [{"status": "ok"}]
    assert recovered == [("example.watcher", "example/grant@1", pin, digest)]
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history

    authorized = []

    def authorize(self, selected, standing, bindings):
        authorized.append((self.standing.label, self.schema, selected, standing, bindings))
        return {"digest": "b" * 64}

    monkeypatch.setattr(watcher.Watcher, "authorize", authorize)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "authorize-recovery",
        "--standing-sha256", "c" * 64, "--binding-key", BINDING,
        "--binding-key", "team/example/verify",
    )
    assert code == 0 and json.loads(out) == {"digest": "b" * 64}
    assert authorized == [
        ("example.watcher", "example/grant@1", pin, "c" * 64, (BINDING, "team/example/verify"))
    ]
    assert machine.selected() == pin and sorted(machine.history.iterdir()) == history


def test_refusals_are_truthful_safe_and_change_nothing(world, monkeypatch, capsys, tmp_path):
    _, folder, machine, pin = world
    secret = "SECRET-ACCOUNT-VALUE-12345.example.invalid"
    (folder / "host.yml").write_text(f"provider_accounts: [{secret}\n")
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "resolve",
        "--binding-key", BINDING, "--host-file", str(folder / "host.yml"),
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "Cannot verify the selected fleet or host configuration." in err
    assert secret not in out + err

    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(tmp_path / "absent"), "show",
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "No such file or directory" in err

    other = configure(tmp_path / "two/configs", "TWO").resolve()
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "show", "--worktree", str(other),
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "Wrong project." in err
    assert machine.selected() == pin


def test_held_replica_refuses_dispatch_and_is_reported(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    upstream = tmp_path / "upstream"
    upstream.mkdir()
    config = configure(upstream / "configs", "ONE")
    git(upstream, "init", "-q", "-b", "master")
    git(upstream, "add", "configs")
    git(upstream, "commit", "-qm", "first")
    repo = tmp_path / "checkout"
    git(tmp_path, "clone", "-q", str(upstream), str(repo))
    folder = repo / "configs"
    write_host(folder)
    project = Project(folder)
    pin = project.bind(repo=repo)
    assignment, placement = inputs(tmp_path)
    calls = []

    def deliver(*args, **kwargs):
        calls.append(args)
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", deliver)
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(folder), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["revision"] and "checked" in shown and "replicas" not in shown

    monkeypatch.setattr(
        tracking.Tracker, "sync_replicas",
        lambda self, selected: {"status": "held", "reason": "replica busy"},
    )
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--host-file", str(folder / "host.yml"),
        "--assignment", str(assignment), "--placement", str(placement),
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "Fleet replica sync held. Check fleet selection --sync." in err
    assert not calls

    monkeypatch.setattr(
        direct, "resolve_direct", lambda *args, **kwargs: route(pin, folder / "host.yml")
    )
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "resolve",
        "--binding-key", BINDING, "--host-file", str(folder / "host.yml"),
    )
    assert code == 0
    proposal = json.loads(out)
    assert proposal["source"] == "origin/master" and proposal["replicas"]["status"] == "held"
    assert proposal["config_dir"] == str(pin)

    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "show", "--sync",
    )
    assert code == 0
    shown = json.loads(out)
    assert shown["replicas"]["status"] == "held" and shown["revision"]
    assert "checked" in shown


def test_watcher_commands_use_project_setting_and_explicit_label(world, monkeypatch, capsys):
    _, folder, machine, pin = world
    seen = []

    def recover(self, selected, digest):
        seen.append((self.standing.label, self.schema, selected, digest))
        return []

    monkeypatch.setattr(watcher.Watcher, "recover", recover)
    digest = "a" * 64
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(folder), "recover", "--digest", digest)
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "The project settings name no watcher label." in err
    write_watcher(folder, label="example.watcher")
    code, _, _ = invoke(monkeypatch, capsys, "--config-dir", str(folder), "recover", "--digest", digest)
    assert code == 0 and seen[-1] == ("example.watcher", watcher._SCHEMA, pin, digest)
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "recover", "--digest", digest,
        "--label", "example.explicit",
    )
    assert code == 0 and seen[-1][:2] == ("example.explicit", "example/grant@1")
    ticks = []
    monkeypatch.setattr(
        watcher.Watcher, "tick",
        lambda self: ticks.append((self.standing.label, self.schema)) or [],
    )
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(folder), "tick")
    assert code == 0 and json.loads(out) == []
    assert ticks[-1] == ("example.watcher", "example/grant@1")
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "tick", "--label", "example.explicit",
    )
    assert code == 0 and ticks[-1] == ("example.explicit", "example/grant@1")
    authorized = []

    def authorize(self, selected, standing, bindings):
        authorized.append((self.standing.label, self.schema, selected, standing, bindings))
        return {"digest": "c" * 64}

    monkeypatch.setattr(watcher.Watcher, "authorize", authorize)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "authorize-recovery",
        "--standing-sha256", "b" * 64, "--binding-key", BINDING,
    )
    assert code == 0 and authorized == [
        ("example.watcher", "example/grant@1", pin, "b" * 64, (BINDING,))
    ]
    assert machine.selected() == pin


def test_chosen_folder_cannot_recover_or_authorize(world, monkeypatch, capsys, tmp_path):
    _, folder, machine, pin = world
    chosen = tmp_path / "chosen"
    shutil.copytree(folder, chosen, ignore=shutil.ignore_patterns("host.yml"))
    write_watcher(chosen, label="example.watcher")
    for command in (["recover", "--digest", "a" * 64], [
        "authorize-recovery", "--standing-sha256", "b" * 64, "--binding-key", BINDING,
    ]):
        code, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(chosen), *command,
        )
        assert code == 1 and json.loads(out)["status"] == "held"
        assert "not a registered project" in err
    assert machine.selected() == pin


def test_refusal_reason_does_not_echo_parser_text():
    from kontor_fleet.apply import _reason

    reason = _reason(direct.yaml.YAMLError("SECRET-PARSER-TEXT"))
    assert reason == "Invalid YAML configuration."
    assert "SECRET-PARSER-TEXT" not in reason

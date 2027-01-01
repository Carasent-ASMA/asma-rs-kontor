"""Thin-layer parity for the six agent-work commands on synthetic projects."""

from __future__ import annotations

import errno
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import direct, dispatch, guidance, tracking, watcher  # noqa: E402
from kontor_fleet.__main__ import main  # noqa: E402
from kontor_fleet.project import Project  # noqa: E402
from test_fleet_project import (  # noqa: E402
    _local_state,
    _os_error_at,
    _pending_world,
    _remove_local_pin,
    assert_private_local_pin,
    configure,
    fixed_umask,
)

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


def tree(root: Path):
    return {
        str(path.relative_to(root)): path.read_bytes() if path.is_file() else None
        for path in sorted(root.rglob("*"))
    }


@pytest.fixture
def world(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    folder = configure(tmp_path / "one/configs", "ONE").resolve()
    write_host(folder)
    machine = Project(folder)
    pin = machine.bind()
    return tmp_path, folder, machine, pin


@pytest.fixture(params=["local", "tracked"])
def saved_world(request, tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    if request.param == "tracked":
        upstream = tmp_path / "upstream"
        upstream.mkdir()
        configure(upstream / "configs", "ONE")
        git(upstream, "init", "-q", "-b", "master")
        git(upstream, "add", "configs")
        git(upstream, "commit", "-qm", "first")
        repo = tmp_path / "checkout"
        git(tmp_path, "clone", "-q", str(upstream), str(repo))
        folder = repo / "configs"
        write_host(folder)
        machine = Project(folder)
        pin = machine.bind(repo=repo)
    else:
        folder = configure(tmp_path / "one/configs", "ONE").resolve()
        write_host(folder)
        machine = Project(folder)
        pin = machine.bind()
    return tmp_path, folder, machine, pin


def test_saved_snapshot_commands_use_it_without_moving_selection(
    saved_world, monkeypatch, capsys
):
    tmp_path, folder, machine, pin = saved_world
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    assignment, placement = inputs(tmp_path)
    outcome = tmp_path / "result.json"
    outcome.write_text("{}")
    host = folder / "host.yml"
    selected = machine.selector.read_bytes()
    state_before = tree(machine.state)
    snapshot_before = tree(pin)

    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["config_dir"] == str(pin)
    assert shown["policy_hash"] == sha((pin / "orchestration/fleet.yml").read_bytes())
    assert shown["source"] == "override"

    routes, prepared = [], []
    def resolve(selected_pin, host_path, binding, **kwargs):
        routes.append((selected_pin, host_path))
        return route(selected_pin, host_path)
    monkeypatch.setattr(direct, "resolve_direct", resolve)
    monkeypatch.setattr(
        guidance, "prepare",
        lambda where, proposal, assignment_path, *, preview: preview is True and prepared.append(where) or {"brief": "Check"},
    )
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "resolve",
        "--binding-key", BINDING, "--assignment", str(assignment),
    )
    assert code == 0
    proposal = json.loads(out)
    assert proposal["config_dir"] == str(pin) and proposal["source"] == "override"
    assert routes == [(pin, host)] and prepared == [pin]
    assert proposal["guidance"] == {"brief": "Check"}

    recorded = []
    monkeypatch.setattr(
        guidance, "record",
        lambda where, result: recorded.append((where, result)) or {"status": "recorded"},
    )
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "result",
        "--result", str(outcome),
    )
    assert code == 0 and json.loads(out) == {"status": "recorded"}
    assert recorded == [(pin, outcome)]

    delivered, registered = [], []
    def deliver(selected_pin, host_path, binding, assignment_path, placement_path, *args, **kwargs):
        record = dict(selected=selected_pin, host=host_path, kwargs=kwargs)
        if kwargs.get("watch_grant") is not None:
            record["grant"] = kwargs["watch_grant"](selected_pin, binding)
        delivered.append(record)
        return {"status": "accepted"}
    def register(self, selected_pin, binding, host_path=None, **kwargs):
        registered.append((self.standing.label, self.schema, self.standing.config, self.tracker, selected_pin))
        return f"{self.standing.label}:{self.schema}"
    monkeypatch.setattr(dispatch, "dispatch", deliver)
    monkeypatch.setattr(watcher.Watcher, "registration", register)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0
    answer = json.loads(out)
    assert answer["config_dir"] == str(pin) and answer["snapshot"] == pin.name
    assert delivered[-1]["selected"] == pin and delivered[-1]["host"] == host
    assert delivered[-1]["kwargs"]["supervise"]
    assert delivered[-1]["grant"] == "example.watcher:example/grant@1"
    assert registered[-1][:3] == ("example.watcher", "example/grant@1", folder)
    assert registered[-1][4] == pin
    if isinstance(registered[-1][3], Project):
        assert registered[-1][3].config == folder
    else:
        assert registered[-1][3].selector == machine.selector

    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "dispatch", "--observe",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0
    assert delivered[-1]["selected"] == pin and delivered[-1]["host"] == host
    assert delivered[-1]["kwargs"]["observe"] and not delivered[-1]["kwargs"]["supervise"]
    assert json.loads(out)["config_dir"] == str(pin)

    recovered = []
    def recover(self, selected_pin, digest):
        recovered.append(
            (self.standing.label, self.schema, self.standing.config, selected_pin, digest)
        )
        return []
    monkeypatch.setattr(watcher.Watcher, "recover", recover)
    digest = "a" * 64
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "recover", "--digest", digest,
    )
    assert code == 0 and json.loads(out) == []
    assert recovered == [
        ("example.watcher", "example/grant@1", folder, pin, digest)
    ]

    authorized = []
    def authorize(self, selected_pin, standing, bindings):
        authorized.append(
            (self.standing.label, self.schema, self.standing.config, selected_pin, standing, bindings)
        )
        return {"digest": "b" * 64}
    monkeypatch.setattr(watcher.Watcher, "authorize", authorize)
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "authorize-recovery",
        "--standing-sha256", "c" * 64, "--binding-key", BINDING,
    )
    assert code == 0 and json.loads(out) == {"digest": "b" * 64}
    assert authorized == [
        ("example.watcher", "example/grant@1", folder, pin, "c" * 64, (BINDING,))
    ]
    assert machine.selector.read_bytes() == selected
    assert tree(machine.state) == state_before and tree(pin) == snapshot_before


def test_dispatch_answer_config_dir_is_accepted_by_result(world, monkeypatch, capsys):
    tmp_path, folder, machine, pin = world
    assignment, placement = inputs(tmp_path)
    outcome = tmp_path / "result.json"
    outcome.write_text("{}")
    monkeypatch.setattr(dispatch, "dispatch", lambda *args, **kwargs: {"status": "accepted"})
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "dispatch",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0
    answered = json.loads(out)["config_dir"]
    assert answered == str(pin)
    recorded = []
    monkeypatch.setattr(
        guidance, "record",
        lambda where, result: recorded.append((where, result)) or {"status": "recorded"},
    )
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", answered, "result", "--result", str(outcome),
    )
    assert code == 0 and recorded == [(pin, outcome)]
    assert machine.selected() == pin


def test_saved_snapshot_works_from_kontor_config_dir(saved_world, monkeypatch, capsys):
    tmp_path, _, machine, pin = saved_world
    outcome = tmp_path / "result.json"
    outcome.write_text("{}")
    recorded = []
    monkeypatch.setenv("KONTOR_CONFIG_DIR", str(pin))
    monkeypatch.setattr(
        guidance, "record",
        lambda where, result: recorded.append((where, result)) or {"status": "recorded"},
    )
    code, _, _ = invoke(monkeypatch, capsys, "result", "--result", str(outcome))
    assert code == 0 and recorded == [(pin, outcome)]
    assert machine.selected() == pin


@pytest.fixture
def snapshot_dispatch(tmp_path, monkeypatch):
    import test_fleet_dispatch as delivery

    client = delivery.Dispatch()
    original = client.resolve
    def resolve(path, host, binding, **kwargs):
        result = original(path, host, binding, **kwargs)
        result["policy_hash"] = sha((Path(path) / "orchestration/fleet.yml").read_bytes())
        return result
    client.resolve = resolve
    client.setUp()
    try:
        client.reject = False
        client.config = client.root / "orchestration/tooling.yml"
        (client.root / "orchestration/fleet.yml").write_text(
            "schema_version: 2\n"
            "domains:\n"
            "  local:\n"
            "    provider: example\n"
            "    accounts: [one]\n"
            "models:\n"
            "  m:\n"
            "    domain: local\n"
            "    id: a/b\n"
            "    vendor: example\n"
            "    efforts: [high]\n"
            "chains:\n"
            "  c: [[m@high]]\n"
            "bindings:\n"
            "  team/example/make: c\n"
        )
        state = tmp_path / "state"
        state.mkdir(mode=0o700)
        monkeypatch.setenv("XDG_STATE_HOME", str(state))
        project = Project(client.root)
        pin = project.bind()
        monkeypatch.setattr(watcher, "check_handoff", lambda *_: None)
        yield client, project, pin
    finally:
        client.doCleanups()


def test_second_dispatch_through_saved_snapshot_starts_nothing(
    snapshot_dispatch, monkeypatch, capsys
):
    client, project, pin = snapshot_dispatch
    flags = [
        "--config-dir", str(pin), "dispatch",
        "--binding-key", BINDING,
        "--host-file", str(client.host),
        "--assignment", str(client.assignment),
        "--placement", str(client.place),
        "--excluded-vendor", "excluded",
    ]
    code, out, _ = invoke(monkeypatch, capsys, *flags)
    assert code == 0 and json.loads(out)["config_dir"] == str(pin)
    assert len(client.agents) == 1 and len(client.sends) == 1
    code, out, _ = invoke(monkeypatch, capsys, *flags)
    assert code == 0
    assert len(client.agents) == 1 and len(client.sends) == 1
    assert project.selected() == pin


def test_dispatch_with_older_saved_snapshot_starts_job_with_that_policy(
    snapshot_dispatch, monkeypatch, capsys
):
    client, project, old = snapshot_dispatch
    old_policy = sha((old / "orchestration/fleet.yml").read_bytes())
    fleet = client.root / "orchestration/fleet.yml"
    fleet.write_text(fleet.read_text() + "# newer policy\n")
    newer = project.current(force=True)
    new_policy = sha((newer / "orchestration/fleet.yml").read_bytes())
    assert newer != old and new_policy != old_policy and project.selected() == newer
    flags = [
        "--config-dir", str(old), "dispatch",
        "--binding-key", BINDING,
        "--host-file", str(client.host),
        "--assignment", str(client.assignment),
        "--placement", str(client.place),
        "--excluded-vendor", "excluded",
    ]
    code, out, err = invoke(monkeypatch, capsys, *flags)
    assert code == 0, err
    assert json.loads(out)["config_dir"] == str(old)
    assert len(client.agents) == 1 and len(client.sends) == 1
    labels = client.agents[0]["seat"]["labels"]
    assert labels["fleet"] == old_policy and labels["fleet"] != new_policy
    assert project.selected() == newer


def test_saved_snapshot_uses_its_owner_not_another_project(
    world, tmp_path, monkeypatch, capsys
):
    _, folder, machine, pin = world
    write_watcher(folder, label="example.a", schema="example/a@1")
    other = configure(tmp_path / "two/configs", "TWO").resolve()
    write_host(other)
    other_machine = Project(other)
    other_pin = other_machine.bind()
    write_watcher(other, label="example.b", schema="example/b@1")
    assignment, placement = inputs(tmp_path)
    labels = []
    def deliver(selected_pin, host_path, binding, assignment_path, placement_path, *args, **kwargs):
        if kwargs.get("watch_grant") is not None:
            kwargs["watch_grant"](selected_pin, binding)
        return {"status": "accepted"}
    def register(self, selected_pin, binding, host_path=None, **kwargs):
        labels.append((self.standing.label, self.schema))
        return f"{self.standing.label}:{self.schema}"
    monkeypatch.setattr(dispatch, "dispatch", deliver)
    monkeypatch.setattr(watcher.Watcher, "registration", register)
    for owner, project, snapshot, label, schema in (
        (machine, folder, pin, "example.a", "example/a@1"),
        (other_machine, other, other_pin, "example.b", "example/b@1"),
    ):
        code, out, _ = invoke(
            monkeypatch, capsys, "--config-dir", str(snapshot), "dispatch",
            "--binding-key", BINDING, "--assignment", str(assignment),
            "--placement", str(placement),
        )
        assert code == 0 and json.loads(out)["config_dir"] == str(snapshot)
        assert labels[-1] == (label, schema)
        assert owner.selected() == snapshot


def test_older_saved_snapshot_uses_that_snapshot_without_moving_selection(
    world, monkeypatch, capsys, tmp_path
):
    tmp_path, folder, machine, old = world
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    fleet = folder / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# newer policy\n")
    newer = machine.current(force=True)
    assert newer != old and machine.selected() == newer
    selected = machine.selector.read_bytes()
    host = folder / "host.yml"

    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(old), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["config_dir"] == str(old)
    assert shown["policy_hash"] == sha((old / "orchestration/fleet.yml").read_bytes())
    assert shown["policy_hash"] != sha(fleet.read_bytes())

    seen = []
    monkeypatch.setattr(
        direct, "resolve_direct",
        lambda pin, host_path, binding, **kwargs: seen.append((pin, host_path)) or route(pin, host_path),
    )
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(old), "resolve",
        "--binding-key", BINDING,
    )
    assert code == 0
    proposal = json.loads(out)
    assert proposal["config_dir"] == str(old)
    assert proposal["policy_hash"] == shown["policy_hash"]
    assert seen == [(old, host)]

    assignment, placement = inputs(tmp_path)
    outcome = tmp_path / "outcome.json"
    outcome.write_text("{}")
    recorded = []
    monkeypatch.setattr(
        guidance, "record",
        lambda where, result: recorded.append(where) or {"status": "recorded"},
    )
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(old), "result",
        "--result", str(outcome),
    )
    assert code == 0 and recorded == [old]

    delivered = []
    monkeypatch.setattr(
        dispatch, "dispatch",
        lambda pin, host_path, *args, **kwargs: delivered.append((pin, host_path, kwargs))
        or {"status": "accepted"},
    )
    code, out, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(old), "dispatch", "--observe",
        "--binding-key", BINDING, "--assignment", str(assignment),
        "--placement", str(placement),
    )
    assert code == 0 and delivered[-1][0] == old and delivered[-1][2]["observe"]
    assert json.loads(out)["config_dir"] == str(old)

    recovered = []
    monkeypatch.setattr(
        watcher.Watcher, "recover",
        lambda self, pin, digest: recovered.append(pin) or [],
    )
    code, _, _ = invoke(
        monkeypatch, capsys, "--config-dir", str(old), "recover", "--digest", "a" * 64,
    )
    assert code == 0 and recovered == [old]
    assert machine.selector.read_bytes() == selected and machine.selected() == newer


def test_show_sync_with_snapshot_leaves_owner_pending_edit_alone(
    world, monkeypatch, capsys
):
    _, folder, machine, pin = world
    fleet = folder / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# pending edit\n")
    selector = machine.selector.read_bytes()
    history = sorted(machine.history.iterdir())
    state_before = tree(machine.state)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "show", "--sync",
    )
    assert code == 0, err
    shown = json.loads(out)
    assert shown["config_dir"] == str(pin) and shown["source"] == "override"
    assert shown["policy_hash"] == sha((pin / "orchestration/fleet.yml").read_bytes())
    assert shown["policy_hash"] != sha(fleet.read_bytes())
    assert machine.selector.read_bytes() == selector
    assert sorted(machine.history.iterdir()) == history
    assert tree(machine.state) == state_before


def test_saved_snapshot_refusals_keep_state_unchanged(saved_world, monkeypatch, capsys):
    tmp_path, _, machine, pin = saved_world
    selector = machine.selector.read_bytes()
    original_mode = pin.stat().st_mode & 0o777
    state_mode = machine.state.stat().st_mode & 0o777

    fleet = pin / "orchestration/fleet.yml"
    fleet.chmod(0o600)
    fleet.write_bytes(fleet.read_bytes() + b"# changed\n")
    before = tree(machine.state)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
    assert code == 1 and json.loads(out)["status"] == "held" and err.strip()
    assert tree(machine.state) == before and machine.selector.read_bytes() == selector

    renamed = pin.parent / "renamed"
    pin.rename(renamed)
    before = tree(machine.state)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(renamed), "show")
    assert code == 1 and json.loads(out)["status"] == "held" and err.strip()
    assert tree(machine.state) == before and machine.selector.read_bytes() == selector
    renamed.rename(pin)
    fleet.chmod(0o600)
    fleet.write_bytes(fleet.read_bytes().removesuffix(b"# changed\n"))
    fleet.chmod(0o400)

    linked = pin.parent / "linked"
    linked.symlink_to(pin)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(linked), "show")
    assert code == 1 and json.loads(out)["status"] == "held" and "without links" in err
    linked.unlink()

    other = configure(tmp_path / "two/configs", "TWO").resolve()
    other_pin = Project(other).bind()
    imported = pin.parent / other_pin.name
    shutil.copytree(other_pin, imported)
    before = tree(machine.state)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(imported), "show")
    assert code == 1 and json.loads(out)["status"] == "held" and err.strip()
    assert tree(machine.state) == before and machine.selector.read_bytes() == selector
    shutil.rmtree(imported)

    before = tree(machine.state)
    pin.chmod(0o777)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
    assert code == 1 and json.loads(out)["status"] == "held" and err.strip()
    pin.chmod(original_mode)
    machine.state.chmod(0o755)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
    assert code == 1 and "Expected private project state." in err
    machine.state.chmod(state_mode)
    real_uid = os.getuid()
    with monkeypatch.context() as patch_uid:
        patch_uid.setattr("kontor_fleet.project.os.getuid", lambda: real_uid + 1)
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
    assert code == 1 and json.loads(out)["status"] == "held" and err.strip()
    assert tree(machine.state) == before and machine.selector.read_bytes() == selector


def test_saved_snapshot_unreadable_owner_has_plain_reason(
    saved_world, tmp_path, monkeypatch, capsys
):
    tmp_path, folder, machine, pin = saved_world
    reason = (
        "The project folder of this saved snapshot cannot be found or read; "
        "name the present configuration folder with --config-dir."
    )
    selector = machine.selector.read_bytes()
    moved = tmp_path / "moved-config"
    folder.rename(moved)
    try:
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
    finally:
        moved.rename(folder)
    assert code == 1 and json.loads(out)["status"] == "held" and reason in err
    assert str(folder) not in out + err and str(pin) not in out + err
    assert machine.selector.read_bytes() == selector and machine.selected() == pin

    original = machine.record.read_bytes()
    original_mode = stat.S_IMODE(machine.record.lstat().st_mode)
    assert original_mode == 0o600
    try:
        machine.record.write_text("{")
        before = tree(machine.state)
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
        assert code == 1 and json.loads(out)["status"] == "held" and reason in err
        assert str(folder) not in out + err and str(pin) not in out + err
        assert tree(machine.state) == before

        machine.record.unlink()
        before = tree(machine.state)
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
        assert code == 1 and json.loads(out)["status"] == "held" and reason in err
        assert str(folder) not in out + err and str(pin) not in out + err
        assert tree(machine.state) == before

        machine.record.write_bytes(original)
        machine.record.chmod(0o664)
        before = tree(machine.state)
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(pin), "show")
        assert code == 1 and json.loads(out)["status"] == "held" and reason in err
        assert str(folder) not in out + err and str(pin) not in out + err
        assert tree(machine.state) == before
    finally:
        machine.record.write_bytes(original)
        machine.record.chmod(original_mode)
    assert stat.S_IMODE(machine.record.lstat().st_mode) == original_mode
    assert machine.selector.read_bytes() == selector and machine.selected() == pin


def test_chosen_folder_below_state_kontor_not_projects_stays_override(
    world, tmp_path, monkeypatch, capsys
):
    _, folder, machine, pin = world
    chosen = tmp_path / "kontor/chosen"
    shutil.copytree(folder, chosen)
    selector = machine.selector.read_bytes()
    state_before = tree(machine.state)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(chosen), "show",
    )
    assert code == 0, err
    shown = json.loads(out)
    assert shown["source"] == "override" and shown["config_dir"] == str(chosen)
    assert shown["policy_hash"] == sha(
        (chosen / "orchestration/fleet.yml").read_bytes()
    )
    assert machine.selector.read_bytes() == selector
    assert tree(machine.state) == state_before


def test_other_state_folders_and_mutating_commands_refuse_snapshot(
    saved_world, monkeypatch, capsys, tmp_path
):
    tmp_path, _, machine, pin = saved_world
    receipts = machine.state / "receipts"
    receipts.mkdir(mode=0o700)
    enrollment = machine.state / "enrollment"
    enrollment.mkdir(mode=0o700, exist_ok=True)
    before = tree(machine.state)
    for folder in (receipts, enrollment, machine.state):
        code, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(folder), "show",
        )
        assert code == 1 and json.loads(out)["status"] == "held"
        assert "Keep project state outside the configuration." in err
        assert tree(machine.state) == before
    for command in (
        ["apply"],
        ["bind"],
        ["defaults"],
        ["checkpoint", "--epic", "ONE-1"],
    ):
        code, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(pin), *command,
        )
        assert code == 1 and json.loads(out)["status"] == "held"
        assert "Keep project state outside the configuration." in err
        assert tree(machine.state) == before
    assert machine.selected() == pin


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


def test_machine_show_only_promotes_an_edit_with_sync(world, monkeypatch, capsys):
    _, folder, machine, old = world
    fleet = folder / "orchestration/fleet.yml"
    fleet.write_bytes(fleet.read_bytes() + b"# machine edit\n")
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(folder), "show")
    assert code == 0
    shown = json.loads(out)
    assert shown["source"] == "local" and shown["config_dir"] == str(machine.selected())
    assert shown["config_dir"] == str(old)
    code, out, _ = invoke(monkeypatch, capsys, "--config-dir", str(folder), "show", "--sync")
    assert code == 0
    shown = json.loads(out)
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

    def prepare(selected, proposal, assignment_path, *, preview):
        assert preview is True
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

    def edit_fleet(*args, preview):
        assert preview is True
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

    def edit_host(*args, preview):
        assert preview is True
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
    configure(upstream / "configs", "ONE")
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


def test_tick_refuses_saved_snapshot(world, monkeypatch, capsys):
    _, folder, machine, pin = world
    write_watcher(folder, label="example.watcher", schema="example/grant@1")
    ticks = []
    monkeypatch.setattr(
        watcher.Watcher,
        "tick",
        lambda self: ticks.append(self.standing.label) or [],
    )
    selector = machine.selector.read_bytes()
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(pin), "tick",
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "not a registered project" in err
    assert ticks == [] and machine.selector.read_bytes() == selector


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


def _alias_world(tmp_path, monkeypatch, variant, *, watcher_label=None):
    from test_fleet_registration import _legacy_alias

    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    normal, alias = _legacy_alias(root, variant)
    write_host(normal)
    if watcher_label is not None:
        write_watcher(normal, label=watcher_label)
    machine = Project(normal)
    pin = machine.bind()
    return root, normal, alias, machine, pin


def _selected_alias_invoke(monkeypatch, capsys, selector, alias, *args):
    if selector == "environment":
        monkeypatch.setenv("KONTOR_CONFIG_DIR", str(alias))
        return invoke(monkeypatch, capsys, *args)
    monkeypatch.delenv("KONTOR_CONFIG_DIR", raising=False)
    return invoke(monkeypatch, capsys, "--config-dir", str(alias), *args)


@pytest.mark.parametrize("selector", ["flag", "environment"])
@pytest.mark.parametrize("variant", ["leaf", "parent", "composed", "decomposed", "volume"])
def test_registered_alias_show_retained_and_sync_use_machine_selection(
    tmp_path, monkeypatch, capsys, selector, variant
):
    _, normal, alias, machine, pin = _alias_world(tmp_path, monkeypatch, variant)
    before = tree(machine.state)

    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, alias, "show"
    )
    assert code == 0, err
    shown = json.loads(out)
    assert shown["source"] == "local"
    assert shown["config_dir"] == str(pin)
    assert shown["snapshot"] == pin.name
    assert tree(machine.state) == before

    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, alias, "show", "--pin", pin.name
    )
    assert code == 0, err
    retained = json.loads(out)
    assert retained["config_dir"] == str(pin)
    assert retained["snapshot"] == pin.name
    assert tree(machine.state) == before

    (normal / "pending.yml").write_text("pending: true\n")
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, alias, "show"
    )
    assert code == 0, err
    assert json.loads(out)["snapshot"] == pin.name
    assert tree(machine.state) == before

    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, alias, "show", "--sync"
    )
    assert code == 0, err
    refreshed = json.loads(out)
    assert refreshed["source"] == "local"
    assert refreshed["snapshot"] != pin.name
    assert refreshed["config_dir"] == str(machine.selected())
    assert refreshed["snapshot"] == machine.selected().name
    assert refreshed["policy_hash"] == sha(
        (machine.selected() / "orchestration/fleet.yml").read_bytes()
    )


@pytest.mark.parametrize("selector", ["flag", "environment"])
@pytest.mark.parametrize("variant", ["leaf", "parent", "composed", "decomposed", "volume"])
def test_registered_alias_dispatch_tick_and_recover_route_to_owner(
    tmp_path, monkeypatch, capsys, selector, variant
):
    root, normal, alias, machine, pin = _alias_world(
        tmp_path, monkeypatch, variant, watcher_label="example.watcher"
    )
    assignment, placement = inputs(root)
    dispatched = []

    def observe(path, host, binding, assignment_path, placement_path, unavailable, excluded, check, **kwargs):
        dispatched.append((path, host, binding, assignment_path, placement_path, kwargs))
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", observe)
    for observe_only in (False, True):
        command = ["dispatch", "--binding-key", BINDING,
                   "--assignment", str(assignment), "--placement", str(placement)]
        if observe_only:
            command.append("--observe")
        code, out, err = _selected_alias_invoke(
            monkeypatch, capsys, selector, alias, *command
        )
        assert code == 0, err
        assert dispatched[-1][0] == pin
        assert dispatched[-1][5]["observe"] is observe_only
        answer = json.loads(out)
        assert answer["config_dir"] == str(pin)
        assert answer["snapshot"] == pin.name
        assert machine.selected() == pin

    ticks = []
    monkeypatch.setattr(
        watcher.Watcher,
        "tick",
        lambda self: ticks.append(
            (self.tracker.config, self.standing.label, self.standing.config, self.schema)
        ) or [],
    )
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, alias, "tick"
    )
    assert code == 0, err
    assert json.loads(out) == []
    assert ticks[-1] == (
        machine.config, "example.watcher", machine.config, watcher._SCHEMA
    )

    recovered = []

    def recover(self, selected, digest):
        recovered.append(
            (
                self.tracker.config,
                self.standing.label,
                self.standing.config,
                selected,
                digest,
            )
        )
        return []

    monkeypatch.setattr(watcher.Watcher, "recover", recover)
    digest = "a" * 64
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, alias, "recover", "--digest", digest
    )
    assert code == 0, err
    assert recovered[-1] == (
        machine.config,
        "example.watcher",
        machine.config,
        pin,
        digest,
    )

    authorized = []

    def authorize(self, selected, standing, bindings):
        authorized.append(
            (self.tracker.config, self.standing.label, selected, standing, bindings)
        )
        return {"digest": "c" * 64}

    monkeypatch.setattr(watcher.Watcher, "authorize", authorize)
    code, out, err = _selected_alias_invoke(
        monkeypatch,
        capsys,
        selector,
        alias,
        "authorize-recovery",
        "--standing-sha256",
        "b" * 64,
        "--binding-key",
        BINDING,
    )
    assert code == 0, err
    assert authorized[-1] == (
        machine.config,
        "example.watcher",
        pin,
        "b" * 64,
        (BINDING,),
    )


@pytest.mark.parametrize("selector", ["flag", "environment"])
def test_registered_alias_controls_refuse_links_malformed_and_unregistered(
    tmp_path, monkeypatch, capsys, selector
):
    root = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(root / "state"))
    (root / "state").mkdir()
    normal = configure(root / "Work/config", "ONE").resolve()
    write_host(normal)
    machine = Project(normal)
    pin = machine.bind()
    before = tree(machine.state)

    link = root / "linked-config"
    link.symlink_to(normal, target_is_directory=True)
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, link, "show"
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "link" in err.lower()
    assert tree(machine.state) == before

    missing = root / "missing/config"
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, missing, "show"
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert tree(machine.state) == before

    original = machine.record.read_bytes()
    machine.record.write_text("{broken")
    machine.record.chmod(0o600)
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, normal, "show"
    )
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "unreadable" in err.lower()
    assert str(machine.record) in err
    assert machine.record.read_bytes() == b"{broken"
    machine.record.write_bytes(original)
    machine.record.chmod(0o600)

    copy = root / "copy"
    shutil.copytree(machine.config, copy)
    copy_alias = copy.with_name("COPY")
    if not copy_alias.exists() or not copy_alias.samefile(copy):
        copy_alias = copy
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, copy_alias, "show"
    )
    assert code == 0
    shown = json.loads(out)
    assert shown["source"] == "override"
    assert Path(shown["config_dir"]).samefile(copy)
    assert machine.selected() == pin and tree(machine.state) == before

    other = configure(root / "Other/config", "TWO").resolve()
    other_alias = other.with_name("CONFIG")
    if not other_alias.exists() or not other_alias.samefile(other):
        other_alias = other
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, other_alias, "show"
    )
    assert code == 0 and json.loads(out)["source"] == "override"
    assert machine.selected() == pin and tree(machine.state) == before
    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, selector, other_alias, "show", "--sync"
    )
    assert code == 0 and json.loads(out)["source"] == "override"
    assert machine.selected() == pin and tree(machine.state) == before


@pytest.mark.parametrize("variant", ["leaf", "composed", "decomposed"])
def test_registered_alias_selects_its_own_owner_not_another_project(
    tmp_path, monkeypatch, capsys, variant
):
    from test_fleet_registration import _legacy_alias

    root, normal, alias, machine, pin = _alias_world(tmp_path, monkeypatch, variant)
    other_root = root / "other"
    other_root.mkdir()
    other_normal, other_alias = _legacy_alias(other_root, variant, "TWO")
    write_host(other_normal)
    other = Project(other_normal)
    other_pin = other.bind()
    first_before = tree(machine.state)

    code, out, err = _selected_alias_invoke(
        monkeypatch, capsys, "flag", other_alias, "show"
    )
    assert code == 0, err
    shown = json.loads(out)
    assert shown["project"] == other.identity
    assert shown["snapshot"] == other_pin.name
    assert shown["config_dir"] == str(other_pin)
    assert tree(machine.state) == first_before
    assert machine.selected() == pin and other.selected() == other_pin


def _state_alias_world(tmp_path, monkeypatch, variant):
    from test_fleet_registration import _state_alias

    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    config = configure(root / "Work/config", "ONE").resolve()
    write_host(config)
    write_watcher(config, label="example.watcher")
    machine = Project(config)
    pin = machine.bind()
    settings = machine.state / "defaults.json"
    settings.write_text('{"schema_version": 1}\n')
    settings.chmod(0o600)
    return root, normal, alias, config, machine, pin


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
def test_target_recognises_retained_snapshot_typed_in_physical_alias(
    tmp_path, monkeypatch, capsys, variant
):
    from kontor_fleet.__main__ import _target
    from test_fleet_registration import _state_alias

    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    monkeypatch.setenv("XDG_STATE_HOME", str(normal))
    config = configure(root / "Work/config", "ONE").resolve()
    write_host(config)
    machine = Project(config)
    pin = machine.bind()
    typed = alias / pin.relative_to(normal)
    if typed == pin or not typed.exists() or not typed.samefile(pin):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    record_before = machine.record.read_bytes()
    selector_before = machine.selector.read_bytes()
    config_before = tree(machine.config)
    state_before = tree(machine.state)
    owner, own, folder = _target(typed)
    assert owner is not None and not own
    expected = owner.retained(pin.name)
    assert folder == expected and folder.samefile(pin)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(typed), "show"
    )
    assert code == 0, err
    shown = json.loads(out)
    assert shown["source"] == "override" and shown["config_dir"] == str(expected)
    assert shown["policy_hash"] == sha((pin / "orchestration/fleet.yml").read_bytes())
    assert machine.record.read_bytes() == record_before
    assert machine.selector.read_bytes() == selector_before
    assert tree(machine.config) == config_before
    assert tree(machine.state) == state_before


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
@pytest.mark.parametrize("snapshot_spelling", ["alias", "canonical"])
def test_state_root_alias_recognises_snapshot_owner_and_routes_recover_and_dispatch(
    tmp_path, monkeypatch, capsys, variant, snapshot_spelling
):
    from kontor_fleet.__main__ import _target

    root, normal, alias_root, config, machine, pin = _state_alias_world(
        tmp_path, monkeypatch, variant
    )
    record_before = machine.record.read_bytes()
    selector_before = machine.selector.read_bytes()
    config_before = tree(machine.config)
    state_before = tree(machine.state)
    monkeypatch.setenv("XDG_STATE_HOME", str(alias_root))
    typed = alias_root / pin.relative_to(normal) if snapshot_spelling == "alias" else pin
    if snapshot_spelling == "alias":
        assert typed != pin and typed.samefile(pin)
    owner, own, folder = _target(typed)
    assert owner is not None and not own
    expected = owner.retained(pin.name)
    assert folder == expected and folder.samefile(pin)
    assert owner.state == alias_root / "kontor/projects" / machine.identity
    assert owner.selector == alias_root / "kontor/projects" / machine.identity / "selected"
    assert owner.record.samefile(machine.record)
    assert owner.selector.samefile(machine.selector)
    assert owner.config == config

    for _ in range(2):
        code, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(typed), "show"
        )
        assert code == 0, err
        shown = json.loads(out)
        assert shown["source"] == "override"
        assert shown["config_dir"] == str(expected) and shown["project"] == machine.identity
        assert shown["snapshot"] is None
        assert shown["policy_hash"] == sha((pin / "orchestration/fleet.yml").read_bytes())
        assert _target(typed)[2] == expected
    assert tree(machine.config) == config_before
    assert tree(machine.state) == state_before

    recovered = []

    def recover(self, selected, digest):
        recovered.append(
            (
                self.tracker.config,
                self.tracker.selector,
                self.standing.label,
                self.schema,
                selected,
                digest,
            )
        )
        return [{"status": "ok"}]

    monkeypatch.setattr(watcher.Watcher, "recover", recover)
    digest = "a" * 64
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(typed), "recover", "--digest", digest
    )
    assert code == 0, err
    assert json.loads(out) == [{"status": "ok"}]
    trained_config, trained_selector, label, schema, selected, got = recovered[-1]
    assert trained_config == config and trained_selector.samefile(machine.selector)
    assert label == "example.watcher" and got == digest
    assert selected == expected and selected.samefile(pin)
    assert tree(machine.config) == config_before
    assert tree(machine.state) == state_before

    assignment, placement = inputs(root)
    delivered = []

    def observe(
        selected_path, host, binding, assignment_path, placement_path,
        unavailable, excluded, check, **kwargs
    ):
        delivered.append((selected_path, host, binding, kwargs))
        return {"status": "accepted"}

    monkeypatch.setattr(dispatch, "dispatch", observe)
    code, out, err = invoke(
        monkeypatch,
        capsys,
        "--config-dir",
        str(typed),
        "dispatch",
        "--binding-key",
        BINDING,
        "--assignment",
        str(assignment),
        "--placement",
        str(placement),
        "--no-supervise",
    )
    assert code == 0, err
    selected_path, host, binding, kwargs = delivered[-1]
    assert selected_path == expected and selected_path.samefile(pin)
    assert host == config / "host.yml"
    assert binding == BINDING and not kwargs["supervise"]
    answer = json.loads(out)
    assert answer["snapshot"] == pin.name and answer["config_dir"] == str(expected)
    assert tree(machine.config) == config_before
    assert tree(machine.state) == state_before
    assert machine.record.read_bytes() == record_before
    assert machine.selector.read_bytes() == selector_before


@pytest.mark.parametrize("selector", ["flag", "environment"])
@pytest.mark.parametrize("variant", ["normal", "case", "volume", "composed", "decomposed"])
def test_explicit_snapshot_flag_env_routes_older_and_current_without_writes(
    tmp_path, monkeypatch, capsys, selector, variant
):
    from kontor_fleet.__main__ import _target
    from test_fleet_registration import _state_alias

    root = tmp_path.resolve()
    normal, alias = _state_alias(root, variant)
    monkeypatch.setenv("XDG_STATE_HOME", str(alias))
    config = configure(root / "Work/config", "ONE").resolve()
    write_host(config)
    write_watcher(config, label="example.watcher")
    machine = Project(config)
    prior = machine.bind()
    fleet = config / "orchestration/fleet.yml"
    fleet.write_text(fleet.read_text() + "\n# changed settings\n")
    current = machine.current(force=True)
    assert current != prior
    defaults = machine.state / "defaults.json"
    defaults.write_text('{"schema_version": 1, "setting": true}\n')
    defaults.chmod(0o600)
    record_before = machine.record.read_bytes()
    selector_before = machine.selector.read_bytes()
    host_before = (config / "host.yml").read_bytes()
    tooling_before = (config / "orchestration/tooling.yml").read_bytes()
    config_before = tree(config)
    state_before = tree(machine.state)
    assignment, placement = inputs(root)
    recovered, delivered = [], []

    def recover(self, selected, digest):
        recovered.append((self.tracker.config, self.standing.label, selected, digest))
        return [{"status": "ok"}]

    def observe(
        selected_path, host, binding, assignment_path, placement_path,
        unavailable, excluded, check, **kwargs
    ):
        delivered.append((selected_path, host, binding, kwargs))
        return {"status": "accepted"}

    monkeypatch.setattr(watcher.Watcher, "recover", recover)
    monkeypatch.setattr(dispatch, "dispatch", observe)
    for pin in (prior, current):
        expected = Project(config).retained(pin.name)
        assert expected.samefile(pin)
        explicit_paths = [pin]
        if alias != normal or pin == prior:
            canonical = normal / pin.relative_to(alias)
            if canonical != pin:
                explicit_paths.append(canonical)
        for explicit in explicit_paths:
            assert explicit.exists() and explicit.samefile(pin)
            owner, own, folder = _target(explicit)
            assert owner is not None and not own
            assert folder == expected and folder.samefile(pin)
            for _ in range(2):
                code, out, err = _selected_alias_invoke(
                    monkeypatch, capsys, selector, explicit, "show"
                )
                assert code == 0, err
                shown = json.loads(out)
                assert shown["source"] == "override"
                assert shown["config_dir"] == str(expected)
                assert shown["snapshot"] is None
                assert shown["policy_hash"] == sha(
                    (expected / "orchestration/fleet.yml").read_bytes()
                )
                assert _target(explicit)[2] == expected
            code, out, err = _selected_alias_invoke(
                monkeypatch, capsys, selector, explicit, "recover",
                "--digest", "d" * 64,
            )
            assert code == 0, err
            assert json.loads(out) == [{"status": "ok"}]
            assert recovered[-1] == (config, "example.watcher", expected, "d" * 64)
            assert recovered[-1][2] == expected and recovered[-1][2].samefile(pin)
            code, out, err = _selected_alias_invoke(
                monkeypatch, capsys, selector, explicit, "dispatch",
                "--binding-key", BINDING,
                "--assignment", str(assignment),
                "--placement", str(placement),
                "--no-supervise",
            )
            assert code == 0, err
            selected_path, host, binding, kwargs = delivered[-1]
            assert selected_path == expected and selected_path.samefile(pin)
            assert host == config / "host.yml"
            assert binding == BINDING and not kwargs["supervise"]
            answer = json.loads(out)
            assert answer["snapshot"] == pin.name and answer["config_dir"] == str(expected)
            assert machine.record.read_bytes() == record_before
            assert machine.selector.read_bytes() == selector_before
            assert (config / "host.yml").read_bytes() == host_before
            assert (config / "orchestration/tooling.yml").read_bytes() == tooling_before
            assert defaults.read_bytes() == b'{"schema_version": 1, "setting": true}\n'
            assert tree(config) == config_before
            assert tree(machine.state) == state_before
    assert machine.bind() == current
    assert machine.selected() == current
    assert machine.record.read_bytes() == record_before
    assert machine.selector.read_bytes() == selector_before
    assert tree(config) == config_before
    assert tree(machine.state) == state_before


@pytest.mark.parametrize("variant", ["case", "volume", "composed", "decomposed"])
def test_selection_changed_compares_snapshot_paths_physically(
    tmp_path, monkeypatch, variant
):
    from kontor_fleet.__main__ import _selection_changed

    root, normal, alias_root, _, machine, pin = _state_alias_world(
        tmp_path, monkeypatch, variant
    )
    typed = alias_root / pin.relative_to(normal)
    if not typed.exists() or not typed.samefile(pin):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    assert _selection_changed(machine, typed) is False
    assert _selection_changed(machine, pin) is False


def _interrupt_pending(project, monkeypatch, *, shared=None, rebind=False):
    real_replace = os.replace

    def fail_selector(source, target, *args, **kwargs):
        if Path(target).name == "selected":
            raise OSError(28, "No space left on device")
        return real_replace(source, target, *args, **kwargs)

    from kontor_fleet.project import SelectionError

    with monkeypatch.context() as local:
        local.setattr(os, "replace", fail_selector)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind(shared=shared, rebind=rebind)


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
@pytest.mark.parametrize("command", ["bind", "rebind", "sync"])
@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_local_pending_missing_rebuilds_on_explicit_commands_under_umask(
    tmp_path, monkeypatch, capsys, kind, command, mask
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    folder = configure(root / "one/configs", "ONE").resolve()
    machine = Project(folder)
    shared = root / "shared.yml"
    old = None
    if kind == "enrolled-rebind":
        old = machine.bind()
        shared.write_bytes((folder / "orchestration/fleet.yml").read_bytes() + b"\n# shared\n")
        _interrupt_pending(machine, monkeypatch, shared=shared, rebind=True)
    else:
        _interrupt_pending(machine, monkeypatch)
    record = json.loads(machine.record.read_text())
    digest = record["pending_snapshot"]
    pin = machine.history / digest
    assert_private_local_pin(pin)
    old_selector = machine.selector.read_bytes() if machine.selector.exists() else None
    _remove_local_pin(pin)
    assert not pin.exists()
    if kind == "enrolled-rebind":
        args = {
            "bind": ("bind", "--shared-fleet", str(shared)),
            "rebind": ("bind", "--shared-fleet", str(shared), "--rebind"),
            "sync": ("show", "--sync"),
        }[command]
    else:
        args = {
            "bind": ("bind",),
            "rebind": ("bind", "--rebind"),
            "sync": ("show", "--sync"),
        }[command]
    with fixed_umask(mask):
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(folder), *args)
        assert code == 0, (out, err)
        shown = json.loads(out)
        assert shown["config_dir"] == str(pin) and shown["snapshot"] == pin.name
        assert_private_local_pin(pin)
        if old is not None:
            assert machine.retained(old.name) == old
            assert_private_local_pin(old)
            if command == "bind":
                assert old_selector is not None
    record_after = json.loads(machine.record.read_text())
    assert "pending_snapshot" not in record_after
    assert record_after == {k: v for k, v in record.items() if k != "pending_snapshot"}
    assert machine.selector.read_text() == f"{pin}\n"
    assert sorted(machine.history.iterdir()) == sorted(
        [old, pin] if old is not None else [pin]
    )
    if old is not None and command != "bind":
        assert machine.selector.read_bytes() != old_selector


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
def test_pending_missing_read_only_override_and_other_project_stay_unrepaired(
    tmp_path, monkeypatch, capsys, kind
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    folder = configure(root / "one/configs", "ONE").resolve()
    write_host(folder)
    machine = Project(folder)
    other = Project(configure(root / "two/configs", "TWO").resolve())
    other_pin = other.bind()
    other_before = tree(other.state)
    old = None
    shared = root / "shared.yml"
    if kind == "enrolled-rebind":
        old = machine.bind()
        shared.write_bytes((folder / "orchestration/fleet.yml").read_bytes() + b"\n# shared\n")
        _interrupt_pending(machine, monkeypatch, shared=shared, rebind=True)
    else:
        _interrupt_pending(machine, monkeypatch)
    record_bytes = machine.record.read_bytes()
    digest = json.loads(record_bytes)["pending_snapshot"]
    pin = machine.history / digest
    old_selector = machine.selector.read_bytes() if machine.selector.exists() else None
    _remove_local_pin(pin)
    before = tree(machine.state)
    code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(folder), "show")
    assert code == 1 and json.loads(out)["status"] == "held"
    assert "Missing saved snapshot" in err
    assert tree(machine.state) == before
    if old is not None:
        code, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(folder), "show", "--pin", old.name
        )
        assert code == 0, (out, err)
        assert json.loads(out)["snapshot"] == old.name
        assert machine.retained(old.name) == old
        assert tree(machine.state) == before
        for argv in (
            ("--config-dir", str(old), "show"),
            ("--config-dir", str(old), "show", "--sync"),
        ):
            code, out, err = invoke(monkeypatch, capsys, *argv)
            assert code == 0, (out, err)
            shown = json.loads(out)
            assert shown["source"] == "override"
            assert shown["config_dir"] == str(old) and shown["snapshot"] is None
            assert tree(machine.state) == before
    assert other.bind() == other_pin
    assert other.selected() == other_pin
    assert tree(other.state) == other_before
    assert machine.record.read_bytes() == record_bytes
    assert not pin.exists()
    if old_selector is None:
        assert not machine.selector.exists()
    else:
        assert machine.selector.read_bytes() == old_selector


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
def test_pending_missing_changed_source_commands_hold_without_writes(
    tmp_path, monkeypatch, capsys, kind
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    folder = configure(root / "one/configs", "ONE").resolve()
    write_host(folder)
    machine = Project(folder)
    shared = root / "shared.yml"
    if kind == "enrolled-rebind":
        machine.bind()
        shared.write_bytes((folder / "orchestration/fleet.yml").read_bytes() + b"\n# shared\n")
        _interrupt_pending(machine, monkeypatch, shared=shared, rebind=True)
    else:
        _interrupt_pending(machine, monkeypatch)
    record_bytes = machine.record.read_bytes()
    digest = json.loads(record_bytes)["pending_snapshot"]
    pin = machine.history / digest
    _remove_local_pin(pin)
    if kind == "enrolled-rebind":
        shared_backup = shared.read_bytes()
        shared.write_bytes(shared_backup + b"\n# changed\n")
        attempts = (
            ("bind", "--shared-fleet", str(shared)),
            ("bind", "--shared-fleet", str(shared), "--rebind"),
            ("show", "--sync"),
        )
    else:
        fleet = folder / "orchestration/fleet.yml"
        fleet_backup = fleet.read_bytes()
        fleet.write_bytes(fleet_backup + b"\n# changed\n")
        attempts = (("bind",), ("bind", "--rebind"), ("show", "--sync"))
    before = tree(machine.state)
    for argv in attempts:
        code, out, err = invoke(monkeypatch, capsys, "--config-dir", str(folder), *argv)
        assert code == 1 and json.loads(out)["status"] == "held"
        assert "changed" in err or "interrupted" in err
        assert tree(machine.state) == before
    assert machine.record.read_bytes() == record_bytes
    assert not pin.exists()
    if kind == "enrolled-rebind":
        shared.write_bytes(shared_backup)
    else:
        fleet.write_bytes(fleet_backup)
    code, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(folder), "show", "--sync"
    )
    assert code == 0, (out, err)
    assert json.loads(out)["snapshot"] == digest
    assert_private_local_pin(pin)
    assert "pending_snapshot" not in json.loads(machine.record.read_text())


@pytest.mark.parametrize("kind", ["first-bind", "enrolled-rebind"])
@pytest.mark.parametrize("profile", ["healthy", "empty"])
@pytest.mark.parametrize("op", ["bind", "sync"])
@pytest.mark.parametrize("code", [errno.EIO, errno.EACCES])
@pytest.mark.parametrize("persistent", [False, True])
def test_pending_pin_lstat_cli_keeps_real_error_without_advice(
    tmp_path, monkeypatch, capsys, kind, profile, op, code, persistent
):
    world = _pending_world(tmp_path, monkeypatch, kind, profile)
    before = _local_state(world.state)
    if op == "sync":
        args = ("--config-dir", str(world.config), "show", "--sync")
    elif world.shared is not None:
        args = (
            "--config-dir",
            str(world.config),
            "bind",
            "--shared-fleet",
            str(world.shared),
            "--rebind",
        )
    else:
        args = ("--config-dir", str(world.config), "bind")
    hits = []
    real_lstat = Path.lstat

    def fail_lstat(self):
        if self == world.pin:
            hits.append(1)
            if persistent or len(hits) == 1:
                raise OSError(code, os.strerror(code), str(self))
        return real_lstat(self)

    with monkeypatch.context() as patched:
        patched.setattr(Path, "lstat", fail_lstat)
        for _ in range(2 if persistent else 1):
            code_seen, out, err = invoke(monkeypatch, capsys, *args)
            assert code_seen == 1 and json.loads(out)["status"] == "held"
            assert os.strerror(code) in err
            assert "move it aside" not in err
            assert "Invalid configuration history" not in err
            assert _local_state(world.state) == before
    assert hits
    code_seen, out, err = invoke(monkeypatch, capsys, *args)
    if profile == "healthy":
        assert code_seen == 0, (out, err)
        assert "pending_snapshot" not in json.loads(world.project.record.read_text())
        assert_private_local_pin(world.pin)
    else:
        assert code_seen == 1 and "move it aside" in err
        assert _local_state(world.state) == before


@pytest.mark.parametrize("state", ["published", "pending"])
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
def test_cli_snapshot_inspection_errors_preserve_path_and_selection(
    tmp_path, monkeypatch, capsys, state, call, relative, code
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
    else:
        world = _pending_world(tmp_path, monkeypatch, "first-bind", nested=True)
        project, pin = world.project, world.pin
    target = pin / relative if relative else pin
    record_before = project.record.read_bytes()
    selector_before = (
        project.selector.read_bytes() if os.path.lexists(project.selector) else None
    )
    history_before = sorted(path.name for path in project.history.iterdir())
    with _os_error_at(monkeypatch, call, target, code) as hits:
        for args in (
            ("--config-dir", str(project.config), "show"),
            ("--config-dir", str(project.config), "show", "--sync"),
        ):
            code_seen, out, err = invoke(monkeypatch, capsys, *args)
            assert code_seen == 1 and json.loads(out)["status"] == "held"
            assert os.strerror(code) in err
            assert str(target) in err
            assert "move it aside" not in err
            assert "Invalid configuration history" not in err
            assert project.record.read_bytes() == record_before
            assert (
                project.selector.read_bytes()
                if os.path.lexists(project.selector)
                else None
            ) == selector_before
            assert sorted(path.name for path in project.history.iterdir()) == history_before
        assert hits
    code_seen, out, err = invoke(
        monkeypatch, capsys, "--config-dir", str(project.config), "show", "--sync"
    )
    assert code_seen == 0, (out, err)
    assert json.loads(out)["snapshot"] == pin.name
    assert project.selected() == pin
    assert "pending_snapshot" not in json.loads(project.record.read_text())


@pytest.mark.parametrize("op", ["bind", "sync"])
def test_cli_unreadable_nested_configuration_refuses_incomplete_publication(
    tmp_path, monkeypatch, capsys, op
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir(mode=0o700)
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = configure(root / "config", "ONE")
    project = Project(config)
    extra = config / "orchestration/extra"
    if op == "bind":
        extra.mkdir()
        (extra / "goals.yml").write_text("schema_version: 1\n")
        first = None
    else:
        first = project.bind()
        record_before = project.record.read_bytes()
        selector_before = project.selector.read_bytes()
        history_before = sorted(path.name for path in project.history.iterdir())
        extra.mkdir()
        (extra / "goals.yml").write_text("schema_version: 1\n")
    original_mode = stat.S_IMODE(extra.lstat().st_mode)
    extra.chmod(0o000)
    try:
        args = (
            ("--config-dir", str(config), "bind")
            if op == "bind"
            else ("--config-dir", str(config), "show", "--sync")
        )
        code_seen, out, err = invoke(monkeypatch, capsys, *args)
    finally:
        extra.chmod(original_mode)
    assert code_seen == 1 and json.loads(out)["status"] == "held"
    assert os.strerror(errno.EACCES) in err
    assert str(extra) in err
    assert "move it aside" not in err
    assert "Invalid configuration history" not in err
    if op == "bind":
        assert not project.record.exists()
        assert not os.path.lexists(project.selector)
        assert not any(path.is_file() for path in state.rglob("*"))
    else:
        assert project.record.read_bytes() == record_before
        assert project.selector.read_bytes() == selector_before
        assert sorted(path.name for path in project.history.iterdir()) == history_before
        assert project.selected() == first
    if op == "bind":
        code_seen, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(config), "bind"
        )
    else:
        code_seen, out, err = invoke(
            monkeypatch, capsys, "--config-dir", str(config), "show", "--sync"
        )
    assert code_seen == 0, (out, err)
    shown = json.loads(out)
    pin = Path(shown["config_dir"])
    if op == "sync":
        assert pin != first
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert project.selected() == pin
    assert "pending_snapshot" not in json.loads(project.record.read_text())

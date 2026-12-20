"""A published example project, a private job and the simulated native transport."""

import hashlib
import json
import os
import plistlib
import subprocess
import sys
from dataclasses import replace
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

import pytest

import test_fleet_dispatch as delivery
import test_fleet_tracking as projects
from kontor_fleet import direct, guidance, supervision, watcher

world = projects.world
LABEL = "example.delivery"
BINDING = delivery.BINDING


def publish(world, role="DEV", switch=True, native=None):
    tracker, upstream, _, _ = world
    config = upstream / "config/orchestration"
    (config / "orchestration.yml").write_text(
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: TOOL\n  resource_roots: {a: example/a}\n  fleet: orchestration/fleet.yml\n"
    )
    (config / "tooling.yml").write_text(
        "direct_delivery:\n"
        f"  roles: {{{BINDING}: {role}}}\n"
        "  modes: {codex: auto-review, claude: auto}\n"
        f"  watch_bindings: [{BINDING}]\n"
        f"  native_switch_bindings: [{BINDING if switch else ''}]\n"
        + (f"  paseo_project: {{id: {native}, name: {native}}}\n" if native else "")
    )
    projects._git(upstream, "add", "config")
    projects._git(upstream, "commit", "-qm", "update policy")
    return tracker.refresh(Path(tracker.selector.read_text().strip()), force=True)


@pytest.fixture
def installed(world, tmp_path, monkeypatch, request):
    pin = publish(world)
    home = tmp_path.resolve()
    monkeypatch.delenv("PASEO_AGENT_ID", raising=False)
    monkeypatch.delenv("XDG_STATE_HOME", raising=False)
    monkeypatch.setenv("HOME", str(home))
    folder = home / "job"
    folder.mkdir(mode=0o700)
    worker = folder / "tick.py"
    worker.touch()
    delegation = folder / "STANDING-RETRY-DELEGATION.json"
    delegation.write_text(json.dumps(dict(status="active", holders={"lead": "owner"})))
    checkpoint = folder / "checkpoint.json"
    checkpoint.write_text(
        json.dumps(dict(status="active", owner=dict(native_id="owner", session_id="one")))
    )
    checkpoint.chmod(0o600)
    job = home / "Library/LaunchAgents" / (LABEL + ".plist")
    job.parent.mkdir(parents=True)
    job.write_bytes(
        plistlib.dumps(
            dict(
                Label=LABEL,
                ProgramArguments=[str(worker)],
                EnvironmentVariables=dict(
                    AUTONOMY_DELEGATION=str(delegation),
                    AUTONOMY_COORDINATOR="owner",
                    AUTONOMY_SUPERVISION=str(folder),
                ),
            )
        )
    )
    adapter = watcher.LaunchAgent(LABEL, worker=worker.name, holder="lead")
    if getattr(request, "param", None) == "local":
        import shutil

        from kontor_fleet.project import Project
        from test_fleet_project import configure

        root = configure(home / "configs", "LOCAL")
        shutil.copyfile(pin / "orchestration/tooling.yml", root / "orchestration/tooling.yml")
        project = Project(root)
        return watcher.Watcher(project, adapter), project.bind()
    return watcher.Watcher(world[0], adapter, schema="example/supervision@1"), pin


def authorize(installed):
    job, pin = installed
    proof = job.standing()
    stop = proof.folder / "DISABLED"
    stop.touch()
    result = job.authorize(pin, proof.digest, (BINDING,))
    stop.unlink()
    return result["digest"]


def test_grant_is_prospective_private_and_bound_to_job(installed, monkeypatch):
    job, pin = installed
    proof = job.standing()
    assert job.tick() == []
    with pytest.raises(ValueError):
        job.authorize(pin, proof.digest, (BINDING,))
    stop = proof.folder / "DISABLED"
    stop.touch()
    for digest, binding in [(proof.digest, "team/other/unit"), ("0" * 64, BINDING)]:
        with pytest.raises(ValueError):
            job.authorize(pin, digest, (binding,))
    with monkeypatch.context() as child:
        child.setenv("PASEO_AGENT_ID", "agent")
        with pytest.raises(ValueError):
            job.authorize(pin, proof.digest, (BINDING,))
    token = authorize(installed)
    amendment = proof.folder / "DIRECT-SUPERVISION.json"
    assert hashlib.sha256(amendment.read_bytes()).hexdigest() == token
    assert not amendment.stat().st_mode & 0o077
    assert job.registration(pin, BINDING) == token
    assert job.registration(pin, "team/other/unit") is None
    assert watcher.Watcher(job.tracker, job.standing).registration(pin, BINDING) is None
    with pytest.raises(ValueError):
        job.recover(pin, "0" * 64)
    stop.touch()
    assert job.registration(pin, BINDING) is None
    assert job.tick() == []
    with pytest.raises(FileExistsError):
        job.authorize(pin, proof.digest, (BINDING,))
    stop.unlink()
    with monkeypatch.context() as moved:
        moved.setenv("XDG_STATE_HOME", str(proof.folder))
        assert job.registration(pin, BINDING) is None
    checkpoint = proof.folder / "checkpoint.json"
    checkpoint.write_text(checkpoint.read_text().replace('"one"', '"two"'))
    assert job.registration(pin, BINDING) is None


def test_retained_pin_obeys_current_revocations_without_refreshing(world, installed):
    job, pin = installed
    token = authorize(installed)
    projects._policy(world[1] / "config").write_text("version: 2\n")
    latest = publish(world)
    assert job.registration(pin, BINDING) is None
    assert job.registration(latest, BINDING) == token
    assert job.registration(pin, BINDING, retained=True) == token
    publish(world, switch=False)
    assert job.registration(pin, BINDING, retained=True) is None
    publish(world, role="OTHER")
    assert job.registration(pin, BINDING, retained=True) is None
    publish(world, role="DEV")
    (pin / "extra.yml").write_text("modified: true")
    assert job.registration(pin, BINDING, retained=True) is None


@pytest.mark.parametrize(
    "modes,allowed",
    [
        ("codex: auto-review", False),
        ("codex: auto-review, claude: read", False),
        ("codex: auto-review, claude: auto, extra: read", True),
    ],
)
def test_retained_pin_requires_original_modes(world, installed, modes, allowed):
    job, pin = installed
    token = authorize(installed)
    policy = world[1] / "config/orchestration/tooling.yml"
    policy.write_text(policy.read_text().replace("codex: auto-review, claude: auto", modes))
    projects._git(world[1], "commit", "-qam", "change modes")
    job.tracker.refresh(pin, force=True)
    assert job.registration(pin, BINDING, retained=True) == (token if allowed else None)


def test_release_source_is_pinned_and_legacy_schema_is_explicit(installed):
    job, pin = installed
    authorize(installed)
    for tracker in (
        replace(job.tracker, branch="experimental"),
        replace(job.tracker, config_path="other"),
    ):
        with pytest.raises(ValueError):
            replace(job, tracker=tracker).read_grant()
    amendment = job.standing().folder / "DIRECT-SUPERVISION.json"
    original, _ = job.read_grant()
    del original["branch"], original["config_path"]
    amendment.write_text(json.dumps(original))
    assert job.registration(pin, BINDING) == hashlib.sha256(amendment.read_bytes()).hexdigest()
    default = watcher.Watcher(job.tracker, job.standing)
    original["schema"] = default.schema
    amendment.write_text(json.dumps(original))
    assert default.registration(pin, BINDING) is None


def test_idle_tick_neither_creates_state_nor_contacts_git_or_paseo(installed):
    job, _ = installed
    authorize(installed)
    with patch.object(subprocess, "Popen", side_effect=AssertionError("external contact")):
        assert job.tick() == []
        assert not (Path.home() / ".local/state").exists()
        project = job.read_grant()[0]["project"]
        with guidance._history(project):
            pass
        assert job.tick() == []
        guidance._state_file(project).chmod(0o644)
        with pytest.raises(ValueError):
            job.tick()


def proposal():
    now = datetime.now(timezone.utc)
    return {
        key: (now + timedelta(seconds=offset)).strftime("%Y-%m-%dT%H:%M:%SZ")
        for key, offset in (("observed_at", 0), ("valid_until", direct.MAX_AGE))
    }


def test_handoff_rejects_changed_host_or_extended_validity(installed, tmp_path):
    _, pin = installed
    host = tmp_path / "host"
    host.write_text("host")
    route = {
        "policy_hash": hashlib.sha256(projects._policy(pin).read_bytes()).hexdigest(),
        "host_hash": hashlib.sha256(host.read_bytes()).hexdigest(),
        "receipt": {"body": {"selected_validity": proposal()}},
    }
    watcher.check_handoff(pin, host, route)
    host.write_text("different")
    with pytest.raises(ValueError):
        watcher.check_handoff(pin, host, route)
    host.write_text("host")
    route["receipt"]["body"]["selected_validity"]["valid_until"] = "2099-01-01T00:00:00Z"
    with pytest.raises(ValueError):
        watcher.check_handoff(pin, host, route)


@pytest.fixture
def interrupted(installed):
    """Reuse the dispatch fixture's simulated provider, real state and real switch fences."""
    job, pin = installed
    authorize(installed)
    client = delivery.NativeRecovery()
    client.setUp()
    try:
        os.environ.pop("XDG_STATE_HOME", None)
        client.prepare_config()
        client.root = pin
        client.prepare_config = lambda: None
        client.deliver = lambda **kwargs: delivery.Dispatch.deliver(
            client, watch_grant=job.registration, **kwargs
        )

        def resolve(*args, **kwargs):
            route = client.resolve(*args, **kwargs)
            route["receipt"]["body"]["selected_validity"] = proposal()
            return route

        with patch.object(direct, "resolve_direct", resolve):
            client.start()
            assert watcher.pending(client.project)
            yield client
    finally:
        client.doCleanups()


@pytest.mark.parametrize("installed", ["tracked", "local"], indirect=True)
def test_independent_owner_death_serializes_recovery(installed, interrupted):
    job, _ = installed
    program = """
import os, sys
sys.path.insert(0, sys.argv[1])
from kontor_fleet import supervision
with supervision.owner(sys.argv[2], sys.argv[3]) as held:
    assert held
    print('owned', flush=True)
    sys.stdin.readline()
    os._exit(73)
"""
    with subprocess.Popen(
        [
            sys.executable,
            "-B",
            "-I",
            "-c",
            program,
            str(Path(supervision.__file__).resolve().parents[1]),
            interrupted.project,
            delivery.GOAL,
        ],
        text=True,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as owner:
        try:
            assert owner.stdout.readline().strip() == "owned"
            assert job.tick() == []
            assert interrupted.calls == []
        finally:
            owner.communicate("\n", timeout=10)
        assert owner.returncode == 73
    assert job.tick(dry_run=True) == []
    assert interrupted.calls == []
    assert job.tick() == [dict(goal_id=delivery.GOAL, status="reply_observed")]
    assert job.tick() == []
    assert watcher.pending(interrupted.project)  # Unsettled, with no repeated observation.
    assert interrupted.calls == ["plan", "switch", "proof"]
    assert len(interrupted.agents) == len(interrupted.sends) == 1
    assert interrupted.work == "corrected"


@pytest.mark.parametrize("installed", ["local"], indirect=True)
def test_closing_admission_preserves_interrupted_work(installed, interrupted):
    import yaml

    job, original = installed
    token = job.registration(original, BINDING)
    assert token is not None
    policy = job.tracker.config / "orchestration/orchestration.yml"
    rules = yaml.safe_load(policy.read_bytes())
    rules["project"]["capacity"] = {
        "max_delivery_seats": 1,
        "max_parallel_tasks": 1,
        "start_admission": 0,
    }
    policy.write_text(yaml.safe_dump(rules))
    assert job.registration(original, BINDING, retained=True) is None
    assert interrupted.calls == []

    closed = job.tracker.current()
    assert closed != original
    assert job.registration(closed, BINDING) is None
    assert job.registration(closed, BINDING, retained=True) == token
    assert job.registration(original, BINDING, retained=True) == token
    assert job.tick() == [dict(goal_id=delivery.GOAL, status="reply_observed")]
    assert job.tick() == []
    assert interrupted.calls == ["plan", "switch", "proof"]
    assert interrupted.sends == [delivery.PROMPT]
    assert len(interrupted.agents) == 1
    assert interrupted.work == "corrected"
    # Observing a reply does not make the watcher its own deciding reviewer.
    assert watcher.pending(interrupted.project)


@pytest.mark.parametrize("installed", ["tracked", "local"], indirect=True)
def test_new_generation_never_adopts_historical_assignments(installed, interrupted):
    job, _ = installed
    proof = job.standing()
    amendment = proof.folder / "DIRECT-SUPERVISION.json"
    amendment.rename(proof.folder / "previous.json")
    authorize(installed)
    assert job.tick() == [dict(goal_id=delivery.GOAL, status="held")]
    assert watcher.pending(interrupted.project)
    assert interrupted.calls == []


@pytest.mark.parametrize("installed", ["tracked", "local"], indirect=True)
def test_stop_during_native_planning_holds_before_switch(installed, interrupted):
    job, _ = installed
    stop = job.standing().folder / "DISABLED"
    native = delivery.d.continuation._native

    def revoke(attempt, operation):
        assert operation["step"] == "plan"
        stop.touch()
        return native(attempt, operation)

    with patch.object(delivery.d.continuation, "_native", revoke):
        assert job.tick() == [dict(goal_id=delivery.GOAL, status="held")]
    assert interrupted.calls == ["plan"]
    assert watcher.pending(interrupted.project)
    assert job.tick() == []


@pytest.mark.parametrize("before,after", [(None, "two"), ("one", "two"), ("one", None)])
def test_grant_never_moves_between_native_projects(world, installed, before, after):
    job, original = installed
    initial = publish(world, native=before) if before else original
    token = authorize((job, initial))
    assert job.registration(initial, BINDING) == token
    latest = publish(world, native=after)
    assert job.registration(latest, BINDING) is None
    assert job.registration(initial, BINDING, retained=True) is None

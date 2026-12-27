"""A published example project, a private job and the simulated native transport."""

import hashlib
import json
import os
import plistlib
import shutil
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
OTHER_BINDING = "team/example/verify"


def publish(world, role="DEV", switch=True, native=None, watched=(BINDING,)):
    tracker, upstream, _, _ = world
    config = upstream / "config/orchestration"
    roles = ", ".join(f"{binding}: {role}" for binding in watched)
    (config / "orchestration.yml").write_text(
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: TOOL\n  resource_roots: {a: example/a}\n  fleet: orchestration/fleet.yml\n"
    )
    (config / "tooling.yml").write_text(
        "direct_delivery:\n"
        f"  roles: {{{roles}}}\n"
        "  modes: {codex: auto-review, claude: auto}\n"
        f"  watch_bindings: [{', '.join(watched)}]\n"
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
    monkeypatch.setattr(watcher, "_job_report", lambda target: report_for(job))
    adapter = watcher.LaunchAgent(LABEL, worker=worker.name, holder="lead")
    if getattr(request, "param", None) in ("local", "worker"):
        from kontor_fleet.project import Project
        from test_fleet_project import configure

        root = configure(home / "configs", "LOCAL")
        shutil.copyfile(pin / "orchestration/tooling.yml", root / "orchestration/tooling.yml")
        project = Project(root)
        pin = project.bind()
        if request.param == "worker":
            return project_job(project), pin
        return watcher.Watcher(project, adapter, schema="example/supervision@1"), pin
    return watcher.Watcher(world[0], adapter, schema="example/supervision@1"), pin


def report_for(path):
    job = plistlib.loads(path.read_bytes())
    command = job["ProgramArguments"]
    env = "".join(f"\t\t{k} => {v}\n" for k, v in job["EnvironmentVariables"].items())
    args = "".join(f"\t\t{arg}\n" for arg in command)
    return (
        f"gui/{os.getuid()}/{LABEL} = {{\n\tpath = {path}\n\tprogram = {sys.executable}\n"
        f"\targuments = {{\n{args}\t}}\n\tstate = running\n\tpid = {os.getpid()}\n"
        "\tdefault environment = {\n\t\tPATH => /default\n\t}\n"
        f"\tenvironment = {{\n{env}\t}}\n}}\n"
    )


def project_job(project):
    """A private project job in a fixture home. Never register or start a service."""
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    job = plistlib.loads(path.read_bytes())
    delegation = Path(job["EnvironmentVariables"]["AUTONOMY_DELEGATION"])
    delegation.write_text(json.dumps(dict(status="active", holders={"programme_coordinator": "owner"})))
    tools = Path.home() / "tools"
    tools.mkdir(exist_ok=True)
    for name in ("git", "node", "paseo", "kontor"):
        (tools / name).touch(mode=0o700)
    job["EnvironmentVariables"].update(
        XDG_STATE_HOME=str(Path.home() / ".local/state"),
        PATH=str(tools),
    )
    worker = Path(watcher.__file__).resolve().with_name("__main__.py")
    job["ProgramArguments"] = [
        sys.executable, "-I", "-B", str(worker), "--config-dir", str(project.config),
        "tick", "--label", LABEL,
    ]
    path.write_bytes(plistlib.dumps(job))
    return watcher.Watcher(project, watcher.LaunchAgent(LABEL, config=project.config))


def authorize(installed):
    job, pin = installed
    proof = job.standing()
    stop = proof.folder / "DISABLED"
    stop.touch()
    result = job.authorize(pin, proof.digest, (BINDING,))
    stop.unlink()
    return result["digest"]


def running_worker_environment(monkeypatch):
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    service = plistlib.loads(path.read_bytes())
    command = service["ProgramArguments"]
    monkeypatch.setattr(sys, "orig_argv", command)
    for key, value in service["EnvironmentVariables"].items():
        monkeypatch.setenv(key, value)
    return command


def install_observers(monkeypatch, route_held, latest_capacity):
    import types

    package = types.ModuleType("asma_cli")
    package.__path__ = []
    reserves = types.ModuleType("asma_cli.fleet_reserves")
    reserves.route_held = route_held
    reserves.latest_capacity = latest_capacity
    package.fleet_reserves = reserves
    monkeypatch.setitem(sys.modules, "asma_cli", package)
    monkeypatch.setitem(sys.modules, "asma_cli.fleet_reserves", reserves)
    return reserves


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
def enrolled(installed):
    """Reuse the dispatch fixture's simulated provider, real state and real switch fences."""
    job, pin = installed
    authorize(installed)
    client = delivery.NativeRecovery()
    client.setUp()
    try:
        os.environ.pop("XDG_STATE_HOME", None)
        client.prepare_config()
        if job.standing.config is not None:
            resolver = Path.home() / "tools/kontor"
            approved = resolver.rename(Path.home() / "approved-kontor")
            resolver.symlink_to(approved)
            with client.host.open("a") as host:
                host.write(f"\nproject_cli:\n  kontor: {approved}\n")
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
            yield client
    finally:
        client.doCleanups()


@pytest.fixture
def interrupted(enrolled):
    enrolled.start()
    assert watcher.pending(enrolled.project)
    return enrolled


@pytest.fixture
def witnessed(enrolled, request, monkeypatch):
    """A live completion on a host without a durable turn commitment."""
    client = enrolled
    d = delivery.d
    marker = "KONTOR_" + getattr(request, "param", "HANDOFF") + " " + delivery.GOAL
    brief = delivery.TITLE + "\n" + marker
    fields = json.loads(client.assignment.read_text())
    client.assignment.write_text(json.dumps(dict(fields, brief=brief)))
    monkeypatch.setattr(delivery, "PROMPT", brief + "\n\nReturn evidence.")
    client.start()
    client.proof.stop()  # Exercise the production comparison of live and saved evidence.
    a = client.a
    a["rows"].pop()
    a["info"]["Status"] = a["seat"]["status"] = "running"
    client.page = dict(
        session=client.session,
        sid="source",
        input="task",
        prompt=d._sha(delivery.PROMPT),
        first=3,
        seq=5,
        message="checkpoint",
        turn="source-turn",
        last=d._sha(marker),
        footer=d._sha("footer"),
        provider=client.source,
    )

    def finish(*args, recheck):
        assert callable(recheck)
        a["rows"].append(dict(type="assistant_message", messageId="checkpoint", text=marker))
        a["info"]["Status"] = a["seat"]["status"] = "idle"
        return dict(client.page, event=d._sha("event"))

    transport = d.continuation._native

    def native(attempt, operation, **kwargs):
        if operation["step"] != "reply":
            return transport(attempt, operation, **kwargs)
        if "commit" in operation:
            raise ValueError("No committed completion on this host.")
        # Match the native reader's veto on unreconciled failed tools.
        if "rechecked" not in operation and any(
            row.get("status") == "failed" for row in a["rows"]
        ):
            raise ValueError("Unresolved failure.")
        return dict(
            client.page,
            status="idle",
            error=None,
            title=d._sha(delivery.TITLE),
            cwd=str(client.cwd),
            workspace_id="w",
            model="a/b",
            effort="high",
            mode="auto-review",
        )

    with patch.object(d.reply, "wait", finish), patch.object(d.continuation, "_native", native):
        yield client


def lose_owner(client, phase="checking"):
    d = delivery.d
    save = d._save

    def lost(*args, **kwargs):
        save(*args, **kwargs)
        if args[3] == phase:
            raise SystemExit()

    with patch.object(d, "_save", lost), pytest.raises(SystemExit):
        client.deliver(supervise=True)
    state = d._read_state(client.project, delivery.GOAL, observe=True)
    assert state["phase"] == phase
    assert "reply_proof" not in state and not client.sent
    return state


@pytest.mark.parametrize("installed", ["tracked", "local"], indirect=True)
@pytest.mark.parametrize("witnessed", ["HANDOFF", "CHECKPOINT"], indirect=True)
def test_witnessed_checkpoint_survives_owner_loss(installed, witnessed):
    job, _ = installed
    client = witnessed
    d = delivery.d
    state = lose_owner(client)
    assert not state["recovery"]["attempts"]
    assert client.deliver(observe=True)["status"] == "checkpoint"
    assert d._read_state(client.project, delivery.GOAL, observe=True) == state
    job.tick()
    job.tick()
    assert client.calls.count("switch") + len(client.sent) == 1
    after = d._read_state(client.project, delivery.GOAL, observe=True)
    (step,) = after["recovery"]["attempts"]
    assert step["accepted_id"] == (step.get("switch") or step["resume"])["id"]
    assert "reply_proof" not in after  # The next turn needs its own evidence.
    assert "checkpoint_proof" not in after
    assert step["reason"] == ("handoff" if "switch" in step else "checkpoint")
    assert len(client.sends) == len(client.agents) == 1


@pytest.mark.parametrize("change", ["turn", "history", "work", "reply", "grant", "late"])
def test_witnessed_checkpoint_does_not_follow_changed_evidence(installed, witnessed, change):
    job, _ = installed
    state = lose_owner(witnessed)
    if change == "turn":
        witnessed.page["turn"] = "different-turn"
    elif change == "history":
        witnessed.a["rows"][-2]["callId"] = "another-edit"
    elif change == "work":
        witnessed.work = "other-writer"
    elif change == "reply":
        witnessed.a["rows"][-1]["text"] = "Done."
    elif change == "grant":
        folder = job.standing().folder
        (folder / "DIRECT-SUPERVISION.json").rename(folder / "previous.json")
        authorize(installed)
    else:
        witnessed.a["rows"].append(dict(type="user_message", messageId="other", text="New"))
    assert job.tick()[0]["status"] in ("held", "history_unconfirmed")
    assert delivery.d._read_state(witnessed.project, delivery.GOAL, observe=True) == state
    assert witnessed.calls == ["plan"] and not witnessed.sent


def test_witnessed_checkpoint_revoked_after_reservation_never_sends(installed, witnessed):
    job, _ = installed
    d = delivery.d
    save = d._save
    stop = job.standing().folder / "DISABLED"

    def revoke(*args, **kwargs):
        save(*args, **kwargs)
        if args[3] == "resuming":
            stop.touch()

    with patch.object(d, "_save", revoke), pytest.raises(ValueError):
        witnessed.deliver(supervise=True)
    state = d._read_state(witnessed.project, delivery.GOAL, observe=True)
    assert "checkpoint_proof" in state and not state["recovery"]["attempts"]
    assert witnessed.calls == ["plan"] and not witnessed.sent
    assert job.tick() == []


@pytest.mark.parametrize("witnessed", ["HANDOFF", "CHECKPOINT"], indirect=True)
def test_witnessed_checkpoint_rechecks_work_after_final_native_read(witnessed):
    d = delivery.d
    method = "native_switch" if "KONTOR_HANDOFF" in delivery.PROMPT else "native_resume"
    original = getattr(d.continuation, method)

    def check(*args, reserve=None):
        if reserve is None:
            return original(*args)
        confirm = reserve()
        witnessed.work = "another edit during the native read"
        with pytest.raises(ValueError, match="Work changed"):
            confirm()
        return {"withheld": True}

    with patch.object(d.continuation, method, check):
        assert witnessed.deliver(supervise=True)["reason"] == "changed_before_send"
    state = d._read_state(witnessed.project, delivery.GOAL, observe=True)
    assert "checkpoint_proof" in state and not state["recovery"]["attempts"]
    assert not witnessed.sent and "switch" not in witnessed.calls


def test_witnessed_checkpoint_does_not_replay_an_uncertain_reservation(installed, witnessed):
    job, _ = installed
    state = lose_owner(witnessed, "resuming")
    assert "checkpoint_proof" not in state
    assert len(state["recovery"]["attempts"]) == 1
    for _ in range(2):
        assert job.tick()[0]["status"] == "switch_unconfirmed"
    assert witnessed.calls == ["plan"] and not witnessed.sent


def test_witnessed_checkpoint_precedes_planning_and_can_survive_a_proven_refusal(
    installed, witnessed
):
    job, _ = installed
    d = delivery.d
    with patch.object(d.continuation, "native_switch", side_effect=ValueError):
        assert witnessed.deliver(supervise=True)["status"] == "held"
    assert "checkpoint_proof" in d._read_state(witnessed.project, delivery.GOAL, observe=True)
    transport = d.continuation._native

    def refuse(attempt, operation, **kwargs):
        if operation["step"] == "switch":
            kwargs["reserve"]()
            return {"withheld": True}
        return transport(attempt, operation, **kwargs)

    with patch.object(d.continuation, "_native", refuse):
        assert job.tick()[0]["status"] == "held"
    assert "checkpoint_proof" in d._read_state(witnessed.project, delivery.GOAL, observe=True)
    job.tick()
    assert witnessed.calls.count("switch") == 1


def test_witnessed_checkpoint_requires_the_same_native_tail(installed, witnessed):
    d = delivery.d
    with patch.object(d.continuation, "session", return_value=(witnessed.session, 6)):
        assert witnessed.deliver(supervise=True)["status"] == "held"
    state = d._read_state(witnessed.project, delivery.GOAL, observe=True)
    assert "checkpoint_proof" not in state and not state["recovery"]["attempts"]
    assert not witnessed.calls
    assert installed[0].tick()[0]["status"] == "history_unconfirmed"


@pytest.mark.parametrize("witnessed", ["CHECKPOINT"], indirect=True)
@pytest.mark.parametrize(
    "outcome", ["completed", "timeout", "revoked", "checkpoint", "late", "missing",
                "repaired", "changed", "revoked_during_read", "repaired_checkpoint",
                "later_input", "missing_input", "switch_during", "duplicate_before"]
)
def test_watcher_can_witness_its_own_running_continuation_once(installed, witnessed, outcome):
    job, _ = installed
    client = witnessed
    d = delivery.d
    if outcome == "checkpoint":
        # Recover a transport failure before the requested checkpoint.
        client.a["info"]["Status"] = client.a["seat"]["status"] = "error"
        client.a["rows"].append(dict(type="assistant_message", text="[System Error] ETIMEDOUT"))
    else:
        lose_owner(client)
    send = d.continuation.native_resume
    rows = client.a["rows"]

    def resume(*args, **kwargs):
        # The native admission proof requires a finished assistant row.
        # It cannot succeed while the reserved turn is still running.
        if not kwargs.get("reserve") and (
            outcome == "missing" or (
                outcome in ("late", "repaired", "later_input", "missing_input", "switch_during")
                and client.a["info"]["Status"] == "running"
            )
        ):
            raise ValueError("Admission unavailable.")
        result = send(*args, **kwargs)
        if kwargs.get("reserve"):
            rows.pop()
            client.a["info"]["Status"] = client.a["seat"]["status"] = "running"
            if outcome == "duplicate_before":
                rows.append(dict(rows[-1]))
        if result:
            result["turn"] = d._sha("resumed-turn")
        return result

    def finish(state, attempt, labels, history, seconds, *, place, title, recheck):
        assert 10 < seconds <= 60
        step = state["recovery"]["attempts"][-1]
        if outcome in ("late", "missing", "repaired", "later_input", "missing_input", "switch_during"):
            assert step["resume"]["id"] == client.reserved_id and "accepted_id" not in step
        else:
            assert step["accepted_id"] == client.reserved_id
        if outcome == "revoked_during_read":
            (job.standing().folder / "DISABLED").touch()
            recheck()
            pytest.fail("revocation ignored")
        if outcome in ("later_input", "missing_input", "switch_during"):
            original = list(rows)
            if outcome == "later_input":
                rows.append(dict(type="user_message", messageId="other", text="New"))
            elif outcome == "switch_during":
                rows.append(dict(type="provider_switch"))
            else:
                rows.pop()
            verdict = recheck()
            rows[:] = original
            assert verdict == "stop"
            return None
        assert recheck() == "running"
        if outcome == "timeout":
            return {}
        if outcome == "revoked":
            (job.standing().folder / "DISABLED").touch()
        result = "KONTOR_CHECKPOINT " + delivery.GOAL if outcome in (
            "checkpoint", "repaired_checkpoint"
        ) else "Verified."
        client.page.update(
            input=client.reserved_id,
            prompt=step["prompt_hash"],
            first=6,
            seq=8,
            message="result",
            turn="resumed-turn",
            last=d._sha(result),
        )
        repair = outcome in ("repaired", "changed", "repaired_checkpoint")
        if repair:
            shell = dict(type="shell", cwd=place["cwd"], command="make check")
            rows.append(dict(
                type="tool_call", name="shell", callId="first", status="failed",
                detail=dict(shell, exitCode=1), error={"message": "Command exited with code 1"},
            ))
        rows.append(dict(type="tool_call", name="Edit", status="completed", callId="fix"))
        if repair:
            if outcome == "changed":
                shell["command"] = "other"
            rows.append(dict(type="tool_call", name="shell", callId="second", status="completed",
                             detail=dict(shell, exitCode=0)))
            client.page["seq"] = 10
        rows.append(dict(type="assistant_message", messageId="result", text=result))
        client.a["info"]["Status"] = client.a["seat"]["status"] = "idle"
        return dict(client.page, event=d._sha("resumed"))

    with (
        patch.object(d.continuation, "native_resume", resume),
        patch.object(d.reply, "wait", side_effect=finish) as wait,
    ):
        status = job.tick()[0]["status"]
        if outcome == "timeout":
            assert status == "accepted" and job.tick()[0]["status"] == "accepted"
        elif outcome == "duplicate_before":
            assert status == "later_input" and job.tick()[0]["status"] == status
        elif outcome in ("missing", "later_input", "missing_input", "switch_during"):
            assert status == "resume_unconfirmed"
            assert job.tick()[0]["status"] == "resume_unconfirmed"
        elif outcome in ("revoked", "revoked_during_read"):
            assert status == "held" and job.tick() == []
        elif outcome == "checkpoint":
            assert status == "checkpoint"
        elif outcome in ("changed", "repaired_checkpoint"):
            assert status == "history_unconfirmed" and job.tick()[0]["status"] == status
        else:
            assert status == "reply_observed" and job.tick() == []
        if outcome == "repaired":
            observed = client.deliver(observe=True)
            assert observed["status"] == "reply_observed"
            assert "rechecked_sha256" in observed["reply_proof"]
            rows[-2]["callId"] = "substitute"
            assert client.deliver(observe=True)["status"] == "history_unconfirmed"
        assert wait.call_count == int(outcome != "duplicate_before")
    state = d._read_state(client.project, delivery.GOAL, observe=True)
    assert len(client.sent) == 1 and watcher.pending(client.project)
    if outcome in ("completed", "late", "repaired"):
        assert state["reply_proof"]["input_id"] == client.reserved_id
        assert state["reply_proof"]["terminal_event_sha256"] == d._sha("resumed")
    else:
        assert "reply_proof" not in state
        assert ("checkpoint_proof" in state) == (outcome == "checkpoint")


@pytest.mark.parametrize("witnessed", ["HANDOFF"], indirect=True)
@pytest.mark.parametrize("outcome", ["late", "short", "expired", "missing", "revoked", "withheld"])
def test_only_the_issuing_watcher_waits_for_a_witnessed_switch(installed, witnessed, outcome):
    job, _ = installed
    client = witnessed
    d = delivery.d
    lose_owner(client)
    transport = d.continuation._native
    rows = client.a["rows"]
    remaining = 60

    def native(attempt, operation, **kwargs):
        nonlocal remaining
        step = operation["step"]
        if step == "proof" and outcome == "late":
            assert client.a["info"]["Status"] == "idle", "Admission must follow the live wait"
        if step == "switch" and outcome == "withheld":
            kwargs["reserve"]()()
            return {"withheld": True}
        result = transport(attempt, operation, **kwargs)
        if step == "switch":
            # The CLI sees the reserved input before native destination admission.
            rows.pop()
            client.a["info"]["Status"] = client.a["seat"]["status"] = "running"
            client.unproven = True
            remaining = {"short": 6, "expired": 0}.get(outcome, 60)
        elif step == "proof":
            result["admission"]["turn"] = d._sha("switched-turn")
        elif step == "reply" and attempt["provider"] == client.destination:
            result["mode"] = attempt["mode"]
        return result

    def finish(state, attempt, labels, history, seconds, *, place, title):
        (step,) = state["recovery"]["attempts"]
        assert place["cwd"] == client.a["info"]["Cwd"] and title == delivery.TITLE
        target = step["switch"]
        assert step["reason"] == "handoff" and attempt["provider"] == client.destination
        assert target["id"] == history[-1]["messageId"] and "accepted_id" not in step
        assert "admission" not in target
        # The switched turn can take longer than twenty seconds. Never
        # extend a shorter remaining grant.
        if seconds < 22:
            return {}
        if outcome == "revoked":
            (job.standing().folder / "DISABLED").touch()
        client.unproven = outcome == "missing"
        client.page.update(
            session=client.session,
            sid="destination",
            input=target["id"],
            prompt=step["prompt_hash"],
            provider=client.destination,
            first=step["seq"] + 2,
            seq=step["seq"] + 3,
            message="result",
            turn="switched-turn",
            last=d._sha("Verified."),
        )
        rows.append(dict(type="assistant_message", messageId="result", text="Verified."))
        client.a["info"]["Status"] = client.a["seat"]["status"] = "idle"
        return dict(client.page, event=d._sha("switched-event"))

    with (
        patch.object(d.continuation, "_native", native),
        patch.object(d, "_remaining", side_effect=lambda *_: remaining),
        patch.object(d.reply, "wait", side_effect=finish) as wait,
    ):
        status = job.tick()[0]["status"]
        if outcome == "withheld":
            assert status == "held"
        elif outcome == "revoked":
            assert status == "held" and job.tick() == []
        elif outcome == "late":
            assert status == "reply_observed" and job.tick() == []
        else:
            assert status == "switch_unconfirmed"
            assert job.tick()[0]["status"] == "switch_unconfirmed"
        if outcome in ("expired", "withheld"):
            wait.assert_not_called()
        else:
            wait.assert_called_once()
            assert wait.call_args.args[-1] == min(30, remaining)

    state = d._read_state(client.project, delivery.GOAL, observe=True)
    assert len(client.sends) == len(client.agents) == 1 and not client.sent
    assert client.calls.count("switch") == int(outcome != "withheld")
    if outcome == "withheld":
        assert "checkpoint_proof" in state and not state["recovery"]["attempts"]
        return
    (step,) = state["recovery"]["attempts"]
    if outcome == "late":
        proof = state["reply_proof"]
        assert step["accepted_id"] == proof["input_id"] == step["switch"]["id"]
        assert step["switch"]["admission"]["turn"] == d._sha(proof["turn_id"])
        assert proof["terminal_event_sha256"] == d._sha("switched-event")
    else:
        assert "reply_proof" not in state and "accepted_id" not in step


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


def test_watcher_rechecks_consumer_veto_before_switch(installed, interrupted):
    job, pin = installed
    calls = []

    def held(**fields):
        calls.append(fields)
        return True

    assert job.tick(route_held=held) == [dict(goal_id=delivery.GOAL, status="held")]
    assert calls == [dict(config_dir=pin, account="two", provider="claude", model_id="a/b")]
    assert interrupted.calls == []
    assert watcher.pending(interrupted.project)
    assert job.tick(route_held=lambda **_: False) == [
        dict(goal_id=delivery.GOAL, status="reply_observed")
    ]
    assert interrupted.calls == ["plan", "switch", "proof"]


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_cli_dispatch_and_tick_use_installed_fleet_observers(
    installed, enrolled, monkeypatch
):
    from kontor_fleet import __main__ as cli, dispatch

    job, _ = installed
    client = enrolled
    holds = []
    observed = []
    hold = False
    dispatch_call = dispatch._dispatch

    def capture_dispatch(*args, **kwargs):
        observed.append((kwargs.get("route_held"), kwargs.get("latest_capacity")))
        return dispatch_call(*args, **kwargs)

    monkeypatch.setattr(dispatch, "_dispatch", capture_dispatch)

    def route_held(**fields):
        holds.append(fields)
        return hold

    def latest_capacity(**_):
        return None

    install_observers(monkeypatch, route_held, latest_capacity)
    running_worker_environment(monkeypatch)
    root = job.tracker.config
    command = [
        "--config-dir", str(root), "dispatch",
        "--binding-key", BINDING,
        "--host-file", str(client.host),
        "--assignment", str(client.assignment),
        "--placement", str(client.place),
        "--excluded-vendor", "excluded",
        "--label", LABEL,
    ]

    def use_cli(**_):
        return cli.run(cli._commands().parse_args(command))

    client.deliver = use_cli
    client.start()
    state = delivery.d._read_state(client.project, delivery.GOAL, observe=True)
    assert state["route_hold_required"] is True
    assert holds and watcher.pending(client.project)
    assert observed and all(
        held is route_held and capacity is latest_capacity
        for held, capacity in observed
    )
    observed.clear()

    tick = ["--config-dir", str(root), "tick", "--label", LABEL]
    hold = True
    assert cli.run(cli._commands().parse_args(tick)) == [
        dict(goal_id=delivery.GOAL, status="held")
    ]
    assert client.calls == [] and not client.sent
    hold = False
    assert cli.run(cli._commands().parse_args(tick)) == [
        dict(goal_id=delivery.GOAL, status="reply_observed")
    ]
    assert len(client.sent) + client.calls.count("switch") == 1
    assert observed and all(
        held is route_held and capacity is latest_capacity
        for held, capacity in observed
    )


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_cli_tick_without_observer_keeps_required_route_reservation_held(
    installed, enrolled, monkeypatch
):
    from kontor_fleet import __main__ as cli

    job, _ = installed
    client = enrolled
    watched = client.deliver

    def deliver(**kwargs):
        kwargs.setdefault("route_held", lambda **_: False)
        return watched(**kwargs)

    client.deliver = deliver
    client.start()
    running_worker_environment(monkeypatch)
    state = delivery.d._read_state(client.project, delivery.GOAL, observe=True)
    assert state["route_hold_required"] is True
    assert watcher.pending(client.project)

    def unavailable(name):
        raise ModuleNotFoundError(name)

    monkeypatch.setattr(cli.importlib, "import_module", unavailable)
    tick = ["--config-dir", str(job.tracker.config), "tick", "--label", LABEL]
    assert cli.run(cli._commands().parse_args(tick)) == [
        dict(goal_id=delivery.GOAL, status="held")
    ]
    assert client.calls == [] and not client.sent
    assert watcher.pending(client.project)


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_watcher_recover_and_tick_forward_latest_capacity(installed, interrupted, monkeypatch):
    job, pin = installed
    seen = []

    def sweep(path, check_handoff, check_authority, **kwargs):
        seen.append(kwargs)
        return []

    monkeypatch.setattr(supervision, "sweep", sweep)
    digest = job.read_grant()[1]
    running_worker_environment(monkeypatch)

    def capacity(**_):
        return None

    def hold(**_):
        return False

    assert job.tick(route_held=hold, latest_capacity=capacity) == []
    assert job.recover(pin, digest, route_held=hold, latest_capacity=capacity) == []
    assert [(row["route_held"], row["latest_capacity"]) for row in seen] == [
        (hold, capacity),
        (hold, capacity),
    ]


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


@pytest.mark.parametrize("installed", ["tracked", "local"], indirect=True)
@pytest.mark.parametrize("replaced", [False, True])
def test_only_the_original_watcher_can_retire_settled_work(installed, interrupted, replaced):
    job, _ = installed
    if replaced:
        folder = job.standing().folder
        (folder / "DIRECT-SUPERVISION.json").rename(folder / "previous.json")
        authorize(installed)

    with guidance._history(interrupted.project) as db:
        db.execute("INSERT INTO pins VALUES ('pin','test',?,'',0,'','','')", (delivery.GOAL,))
        db.execute("INSERT INTO results VALUES (1,'pin','intervention','a','b','c')")
        before = db.execute("SELECT rowid,goal,request FROM supervised").fetchall()
        assert len(before) == 1

    expected = [dict(goal_id=delivery.GOAL, status="held")] if replaced else []
    outcome = job.tick()
    with guidance._history(interrupted.project) as db:
        remaining = db.execute("SELECT rowid,goal,request FROM supervised").fetchall()
        assert remaining == (before if replaced else [])
    assert outcome == expected
    assert interrupted.calls == []


@pytest.mark.parametrize("settled", [False, True])
def test_mismatched_watch_never_rotates_or_retires_work(installed, interrupted, settled):
    job, _ = installed
    with guidance._history(interrupted.project) as db:
        request = json.loads(db.execute("SELECT request FROM supervised").fetchone()[0])
        # The stored route disagrees with the original reservation, even though
        # it still names a valid grant. A second job makes rotation observable.
        request["excluded"].append("other")
        db.execute("UPDATE supervised SET request=?", (json.dumps(request),))
        supervision.register(db, "another", dict(request, goal_id="another", grant="a" * 64))
        if settled:
            db.execute("INSERT INTO pins VALUES ('pin','test',?,'',0,'','','')", (delivery.GOAL,))
            db.execute("INSERT INTO results VALUES (1,'pin','intervention','a','b','c')")
        query = "SELECT rowid,goal,request FROM supervised ORDER BY rowid"
        before = db.execute(query).fetchall()

    outcomes = job.tick()
    with guidance._history(interrupted.project) as db:
        assert db.execute(query).fetchall() == before
    assert outcomes == [dict(goal_id=g, status="held") for g in (delivery.GOAL, "another")]
    assert interrupted.calls == []


def test_standalone_cli_keeps_one_project_and_holds_a_changed_runtime(installed, tmp_path, monkeypatch):
    from test_fleet_local_watch import local_job

    job, pin = local_job(installed, tmp_path / "other")
    proof = job.standing()
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    service = plistlib.loads(path.read_bytes())
    command = service["ProgramArguments"]
    stop = proof.folder / "DISABLED"
    stop.touch()
    authorize_command = [
        *command[:6], "authorize-recovery", "--label", LABEL, "--standing-sha256", proof.digest,
        "--binding-key", BINDING,
    ]
    issued = subprocess.run(authorize_command, capture_output=True, check=True, timeout=15)
    digest = json.loads(issued.stdout)["digest"]
    stop.unlink()
    assert job.registration(pin, BINDING) == digest
    assert job.read_grant()[0]["schema"] == "kontor/direct-supervision@2"
    assert not watcher.Watcher(installed[0].tracker, job.standing).registration(pin, BINDING)
    with monkeypatch.context() as altered:
        altered.setattr(sys, "version", "different-runtime")
        assert job.registration(pin, BINDING) is None
    with patch.object(watcher, "_job_report", return_value=report_for(path).replace("tick", "show")):
        assert job.registration(pin, BINDING) is None
    with patch.object(watcher, "_job_report", side_effect=ValueError("unloaded")):
        assert job.registration(pin, BINDING) is None
        assert job.tick() == []
    # Nothing enrolled. The real CLI must not inspect a live service or create a ledger.
    assert json.loads(subprocess.check_output(command, timeout=15)) == []
    for field, value in (
        ("Program", sys.executable),
        ("ProgramArguments", [*command[:5], str(pin), *command[6:]]),
        ("ProgramArguments", ["/other/python", *command[1:]]),
        ("ProgramArguments", [*command[:3], str(proof.folder / "tick.py"), *command[4:]]),
        ("ProgramArguments", [*command, "--help"]),
        ("StartInterval", 61),
    ):
        path.write_bytes(plistlib.dumps({**service, field: value}))
        assert job.registration(pin, BINDING) is None
    path.write_bytes(plistlib.dumps(service))
    assert job.registration(pin, BINDING) == digest


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_project_worker_only_running_job_recovers_after_owner_loss(installed, witnessed, monkeypatch):
    from kontor_fleet import __main__ as cli

    job, pin = installed
    client = witnessed
    resolver = Path.home() / "tools/kontor"
    approved = resolver.resolve(strict=True)
    before = lose_owner(client)
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    service = plistlib.loads(path.read_bytes())
    command = service["ProgramArguments"]
    args = cli._commands().parse_args(command[4:])
    digest = job.read_grant()[1]
    # A manually invoked tick, even through the lower-level recovery function, is not a job.
    with pytest.raises(ValueError):
        job.recover(pin, digest)
    with pytest.raises(ValueError):
        cli.run(args)
    monkeypatch.setattr(sys, "orig_argv", command)
    for key, value in service["EnvironmentVariables"].items():
        monkeypatch.setenv(key, value)
    report = report_for(path)
    with patch.object(watcher, "_job_report") as inspect:
        for invalid in (
            "",
            report.replace("running", "waiting"),
            report.replace("--config-dir", "--other-root"),
            report.replace(str(path), "/different/job.plist"),
            report.replace(sys.executable, "/another/python"),
            report.replace(f"pid = {os.getpid()}", "pid = 0"),
            report + f"\tpid = {os.getpid()}\n",
        ):
            inspect.return_value = invalid
            with pytest.raises(ValueError):
                cli.run(args)
        assert delivery.d._read_state(client.project, delivery.GOAL, observe=True) == before
        assert not client.sent and not client.calls.count("switch")
        inspect.return_value = report
        resolver.chmod(0o600)
        with pytest.raises(ValueError, match="kontor"):
            cli.run(args)
        assert delivery.d._read_state(client.project, delivery.GOAL, observe=True) == before
        assert not client.sent and not client.calls.count("switch")
        resolver.chmod(0o700)
        resolver.unlink()
        resolver.touch(mode=0o700)
        assert cli.run(args) == [{"goal_id": delivery.GOAL, "status": "held"}]
        assert delivery.d._read_state(client.project, delivery.GOAL, observe=True) == before
        assert not client.sent and not client.calls.count("switch")
        resolver.unlink()
        resolver.symlink_to(approved)
        (job.tracker.config / "host.yml").write_text("project_cli: {kontor: /unused}\n")
        cli.run(args)
        cli.run(args)
        assert inspect.call_count > 8
    assert len(client.sent) + client.calls.count("switch") == 1
    assert len(client.sends) == len(client.agents) == 1


def test_existing_standalone_grant_remains_readable_but_cannot_be_issued(installed):
    adapter, pin = installed
    legacy = watcher.Watcher(adapter.tracker, adapter.standing)
    proof = legacy.standing()
    stop = proof.folder / "DISABLED"
    stop.touch()
    with pytest.raises(ValueError, match="project worker"):
        legacy.authorize(pin, proof.digest, (BINDING,))
    amendment = proof.folder / "DIRECT-SUPERVISION.json"
    assert not amendment.exists()
    # Model a previously issued standalone v1 grant with its original tracked source.
    authorize(installed)
    grant = json.loads(amendment.read_bytes())
    grant["schema"] = "kontor/direct-supervision@1"
    amendment.write_text(json.dumps(grant))
    digest = hashlib.sha256(amendment.read_bytes()).hexdigest()
    assert legacy.registration(pin, BINDING) == digest
    assert legacy.tick() == []
    assert hashlib.sha256(amendment.read_bytes()).hexdigest() == digest


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_project_worker_needs_its_own_kontor_before_enrollment(installed, monkeypatch):
    job, pin = installed
    proof = job.standing()
    amendment = proof.folder / "DIRECT-SUPERVISION.json"
    stop = proof.folder / "DISABLED"
    stop.touch()
    resolver = Path.home() / "tools/kontor"
    other = resolver.rename(Path.home() / "kontor")
    monkeypatch.setenv("PATH", str(other.parent) + os.pathsep + os.environ["PATH"])
    assert shutil.which("kontor") == str(other)
    with pytest.raises(ValueError, match="kontor"):
        job.authorize(pin, proof.digest, (BINDING,))
    assert not amendment.exists()
    stop.unlink()
    resolver.symlink_to(other)
    host = Path.home() / "outside.yml"
    host.write_text(f"project_cli:\n  kontor: {other}\n")
    token = authorize(installed)
    original = amendment.read_bytes()
    assert job.registration(pin, BINDING, host) == token
    resolver.unlink()
    for executable in (False, True):
        if executable:
            resolver.touch(mode=0o700)  # Different executable shadows the declared one.
        assert job.registration(pin, BINDING, host) is None
        assert job.registration(pin, BINDING, host, retained=True) is None
    resolver.unlink()
    resolver.symlink_to(other)
    assert job.registration(pin, BINDING, host) == token
    assert amendment.read_bytes() == original


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_project_worker_requires_loaded_authority_and_tools(installed, monkeypatch):
    job, pin = installed
    token = authorize(installed)
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    service = plistlib.loads(path.read_bytes())
    report = report_for(path)
    with patch.object(watcher, "_job_report", return_value=report) as read:
        assert job.registration(pin, BINDING) == token
        for key, value in service["EnvironmentVariables"].items():
            line = f"\t\t{key} => {value}\n"
            assert report.count(line) == 1
            for wrong in ("", line * 2, f"\t\t{key} => stale\n"):
                read.return_value = report.replace(line, wrong)
                assert job.registration(pin, BINDING) is None
        read.return_value = report
        with monkeypatch.context() as other:
            other.setattr(sys, "executable", "/different/interpreter")
            assert job.registration(pin, BINDING) is None
        (Path.home() / "tools" / "paseo").unlink()
        assert job.registration(pin, BINDING) is None


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_pending_worker_uses_real_framework_argv(installed, tmp_path):
    """Run the shipped entry point in a fresh interpreter. Fake only the service report."""
    job, pin = installed
    project = job.tracker.identity
    proof = job.standing()
    folder = proof.folder
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    service = plistlib.loads(path.read_bytes())
    package = tmp_path.resolve() / "release" / "kontor_fleet"
    shutil.copytree(
        Path(watcher.__file__).resolve().parent, package, ignore=shutil.ignore_patterns("__pycache__")
    )
    command = service["ProgramArguments"]
    command[3] = str(package / "__main__.py")
    path.write_bytes(plistlib.dumps(service))
    template = report_for(path).replace(f"\tpid = {os.getpid()}\n", "\tpid = $PID\n")
    with (package / "watcher.py").open("a") as copy:
        copy.write(
            f"\n\ndef _job_report(target):\n    return {template!r}.replace('$PID', str(os.getpid()))\n"
        )

    env = {**os.environ, **service["EnvironmentVariables"]}
    stop = folder / "DISABLED"
    stop.touch()
    issue = [
        *command[:6], "authorize-recovery", "--label", LABEL, "--standing-sha256",
        proof.digest, "--binding-key", BINDING,
    ]
    receipt = json.loads(subprocess.check_output(issue, env=env, timeout=15))
    stop.unlink()

    # One settled assignment still owes private watcher cleanup.
    goal = delivery.GOAL
    request = dict(config=str(pin), binding=BINDING, grant=receipt["digest"], goal_id=goal)
    delivery.d._read_state(project, goal, observe=False)
    with guidance._history(project) as db:
        supervision.register(db, goal, request)
        body = dict(revision=1, recovery=dict(watch=guidance._hash(request)))
        db.execute("INSERT INTO dispatch VALUES (?,1,?)", (goal, json.dumps(body)))
        db.execute("INSERT INTO pins VALUES ('pin','test',?,'',0,'','','')", (goal,))
        db.execute("INSERT INTO results VALUES (1,'pin','intervention','a','b','c')")
    assert watcher.pending(project)
    stale = subprocess.run(
        command, env={**env, "AUTONOMY_COORDINATOR": "stale"}, capture_output=True, timeout=15
    )
    assert stale.returncode == 1 and json.loads(stale.stdout)["status"] == "held"
    assert watcher.pending(project)
    assert json.loads(subprocess.check_output(command, env=env, timeout=15)) == []
    assert not watcher.pending(project)
    assert json.loads(subprocess.check_output(command, env=env, timeout=15)) == []


@pytest.mark.parametrize("installed", ["worker"], indirect=True)
def test_worker_requires_declared_state_and_absolute_tool_paths(installed):
    job, pin = installed
    path = Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")
    service = plistlib.loads(path.read_bytes())
    proof = job.standing()
    (proof.folder / "DISABLED").touch()
    for key, value in (("XDG_STATE_HOME", None), ("PATH", None), ("PATH", "bin:/other")):
        env = dict(service["EnvironmentVariables"])
        if value is None:
            del env[key]
        else:
            env[key] = value
        path.write_bytes(plistlib.dumps(dict(service, EnvironmentVariables=env)))
        with pytest.raises(ValueError):
            job.authorize(pin, proof.digest, (BINDING,))
    assert not (proof.folder / "DIRECT-SUPERVISION.json").exists()


def test_private_priorities_retain_old_grants_and_refuse_drift(installed, world, tmp_path):
    worker, previous = installed
    digest = authorize(installed)
    tracker, upstream, _, _ = world
    source = projects._policy(upstream / "config")
    original = "schema_version: 2\nchains: {work: [[first], [second]]}\n"
    source.write_text(original)
    projects._git(upstream, "commit", "-qam", "approved priority order")
    private = tmp_path / "personal.yml"
    private.write_text(original.replace("[first], [second]", "[second], [first]"))
    private.chmod(0o600)
    current = tracker.set_priorities(previous, private)
    assert worker.registration(current, BINDING) == digest
    assert worker.registration(previous, BINDING, retained=True) == digest
    assert worker.registration(previous, BINDING) is None
    private.write_text(original)
    assert worker.registration(current, BINDING) is None
    fresh = tracker.refresh(current)
    assert worker.registration(current, BINDING, retained=True) == digest
    assert worker.registration(fresh, BINDING) == digest
    assert worker.registration(fresh, "team/other/scope") is None


def test_grant_format_mismatch_has_specific_reason_and_setting(installed):
    job, pin = installed
    authorize(installed)
    other = watcher.Watcher(job.tracker, job.standing)
    assert other.registration(pin, BINDING) is None
    reason = other.unwatched_reason(pin, BINDING)
    assert reason == watcher.GRANT_FORMAT
    assert "another format name" in reason
    assert "direct_delivery.watcher.schema" in reason
    with pytest.raises(ValueError, match="another format name") as refused:
        other.recover(pin, "0" * 64)
    assert "direct_delivery.watcher.schema" in str(refused.value)
    assert "Watcher authorization stopped or changed" not in str(refused.value)


@pytest.mark.parametrize("field, value", [("selector", "/another/folder/selected"), ("origin", "0" * 64)])
def test_grant_folder_mismatch_names_project_folder_and_help(installed, field, value):
    job, pin = installed
    authorize(installed)
    amendment = job.standing().folder / "DIRECT-SUPERVISION.json"
    grant = json.loads(amendment.read_bytes())
    grant[field] = value
    amendment.write_text(json.dumps(grant))
    assert job.registration(pin, BINDING) is None
    reason = job.unwatched_reason(pin, BINDING)
    assert reason == watcher.GRANT_FOLDER
    assert reason == (
        "the installed grant is for another project folder; "
        "authorize recovery again for this folder"
    )
    assert "direct_delivery.watcher.schema" not in reason
    assert "/another/folder" not in reason


def test_grant_missing_watched_binding_has_exact_reason(world, installed):
    job, _ = installed
    pin = publish(world, watched=(BINDING, OTHER_BINDING))
    authorize((job, pin))
    assert job.registration(pin, OTHER_BINDING) is None
    reason = job.unwatched_reason(pin, OTHER_BINDING)
    assert reason == "the installed grant does not include this binding"


def test_unwatched_binding_that_fleet_does_not_watch_has_exact_reason(installed):
    job, pin = installed
    authorize(installed)
    assert job.registration(pin, OTHER_BINDING) is None
    reason = job.unwatched_reason(pin, OTHER_BINDING)
    assert reason == "the fleet does not list this role as watched"


def test_recover_without_grant_reports_no_grant_installed(installed):
    job, pin = installed
    with pytest.raises(ValueError) as refused:
        job.recover(pin, "a" * 64)
    assert str(refused.value) == "No grant is installed."

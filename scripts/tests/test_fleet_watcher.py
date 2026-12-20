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
def enrolled(installed):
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

    def finish(*args):
        a["rows"].append(dict(type="assistant_message", messageId="checkpoint", text=marker))
        a["info"]["Status"] = a["seat"]["status"] = "idle"
        return dict(client.page, event=d._sha("event"))

    transport = d.continuation._native

    def native(attempt, operation, **kwargs):
        if operation["step"] != "reply":
            return transport(attempt, operation, **kwargs)
        if "commit" in operation:
            raise ValueError("No committed completion on this host.")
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
    "outcome", ["completed", "timeout", "revoked", "checkpoint", "late", "missing"]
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
            outcome == "missing" or (outcome == "late" and client.a["info"]["Status"] == "running")
        ):
            raise ValueError("Admission unavailable.")
        result = send(*args, **kwargs)
        if kwargs.get("reserve"):
            rows.pop()
            client.a["info"]["Status"] = client.a["seat"]["status"] = "running"
        if result:
            result["turn"] = d._sha("resumed-turn")
        return result

    def finish(state, attempt, labels, history, seconds):
        assert 0 < seconds <= 10
        step = state["recovery"]["attempts"][-1]
        if outcome in ("late", "missing"):
            assert step["resume"]["id"] == client.reserved_id and "accepted_id" not in step
        else:
            assert step["accepted_id"] == client.reserved_id
        if outcome == "timeout":
            return {}
        if outcome == "revoked":
            (job.standing().folder / "DISABLED").touch()
        result = "KONTOR_CHECKPOINT " + delivery.GOAL if outcome == "checkpoint" else "Verified."
        client.page.update(
            input=client.reserved_id,
            prompt=step["prompt_hash"],
            first=6,
            seq=8,
            message="result",
            turn="resumed-turn",
            last=d._sha(result),
        )
        rows.append(dict(type="tool_call", name="Edit", status="completed", callId="fix"))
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
        elif outcome == "missing":
            assert status == "resume_unconfirmed"
            assert job.tick()[0]["status"] == "resume_unconfirmed"
        elif outcome == "revoked":
            assert status == "held" and job.tick() == []
        elif outcome == "checkpoint":
            assert status == "checkpoint"
        else:
            assert status == "reply_observed" and job.tick() == []
        wait.assert_called_once()
    state = d._read_state(client.project, delivery.GOAL, observe=True)
    assert len(client.sent) == 1 and watcher.pending(client.project)
    if outcome in ("completed", "late"):
        assert state["reply_proof"]["input_id"] == client.reserved_id
        assert state["reply_proof"]["terminal_event_sha256"] == d._sha("resumed")
    else:
        assert "reply_proof" not in state
        assert ("checkpoint_proof" in state) == (outcome == "checkpoint")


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

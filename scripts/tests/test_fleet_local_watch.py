"""Local project supervision with the same stopped-job and ownership checks as Git."""

import hashlib
import json
import shutil
from pathlib import Path
from unittest.mock import patch

import pytest
import yaml

from test_fleet_project import configure
import test_fleet_dispatch as delivery
import test_fleet_watcher as watches
from test_fleet_watcher import BINDING, authorize
from kontor_fleet import apply, watcher
from kontor_fleet.project import Project


world = watches.world
installed = watches.installed
enrolled = watches.enrolled
witnessed = watches.witnessed


def local_job(installed, root, *, shared=None):
    _, template = installed
    folder = configure(root, "LOCAL")
    shutil.copyfile(
        template / "orchestration/tooling.yml",
        folder / "orchestration/tooling.yml",
    )
    project = Project(folder)
    pin = project.bind(shared=shared)
    return watches.project_job(project), pin


def test_local_enrollment_requires_stopped_owner_and_never_borrows_a_grant(
    installed, tmp_path
):
    job, pin = local_job(installed, tmp_path / "first")
    with pytest.raises(ValueError):
        job.authorize(pin, job.standing().digest, (BINDING,))
    token = authorize((job, pin))
    assert job.registration(pin, BINDING) == token
    assert installed[0].registration(installed[1], BINDING) is None
    assert job.registration(installed[1], BINDING, retained=True) is None
    assert job.tick() == []
    (job.standing().folder / "DISABLED").touch()
    assert job.registration(pin, BINDING) is None


def test_local_shared_fleet_must_match_selected_and_original_source(
    installed, tmp_path
):
    other = configure(tmp_path / "other", "OTHER")
    shared = other / "orchestration/fleet.yml"
    job, old = local_job(installed, tmp_path / "project", shared=shared)
    project = job.tracker
    token = authorize((job, old))
    shared.write_text(shared.read_text() + "\n# reviewed fleet change\n")
    assert job.registration(old, BINDING, retained=True) is None
    assert project.selected() == old
    latest = project.current()
    assert latest != old and job.registration(latest, BINDING) == token
    assert job.registration(old, BINDING) is None
    assert job.registration(old, BINDING, retained=True) == token
    copy = tmp_path / "copy.yml"
    shutil.copyfile(shared, copy)
    saved = json.loads(project.record.read_bytes())
    project.record.write_text(json.dumps(dict(saved, shared_fleet=str(copy))))
    assert job.registration(latest, BINDING) is None
    assert job.registration(old, BINDING, retained=True) is None


@pytest.mark.parametrize(
    "before,after",
    [
        (": DEV", ": OTHER"),
        ("claude: auto", "claude: auto, extra: read"),
        ("codex: auto-review", "codex: changed"),
        ("watch_bindings:", "omitted:"),
        (
            "native_switch_bindings:",
            f"zerosub_exhaustion_bindings: [{BINDING}]\n  native_switch_bindings:",
        ),
    ],
)
def test_changed_local_permissions_cannot_expand_grant(
    installed, tmp_path, before, after
):
    job, first = local_job(installed, tmp_path / "configs")
    token = authorize((job, first))
    assert job.registration(first, BINDING) == token
    config = job.tracker.config / "orchestration/tooling.yml"
    assert before in config.read_text()
    config.write_text(config.read_text().replace(before, after))
    assert job.registration(first, BINDING) is None
    latest = job.tracker.current()
    assert job.registration(latest, BINDING) is None


def test_local_stop_and_authority_history_remain_effective(installed, tmp_path):
    job, first = local_job(installed, tmp_path / "project")
    token = authorize((job, first))
    config = job.tracker.config / "orchestration/tooling.yml"
    config.write_text(config.read_text().replace("native_switch_bindings:", "omitted:"))
    current = job.tracker.current()
    assert job.registration(current, BINDING) == token
    assert job.registration(first, BINDING, retained=True) is None
    (first / "extra.yml").write_text("changed: true")
    assert job.registration(current, BINDING) is None


def test_existing_watcher_cannot_cross_runtime_state_roots(
    installed, tmp_path, monkeypatch
):
    job, pin = local_job(installed, tmp_path / "configs")
    proof = job.standing()
    token = authorize((job, pin))
    assert job.registration(pin, BINDING) == token
    other = tmp_path / "second"
    other.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(other))
    sibling = Project(job.tracker.config)
    sibling_pin = sibling.bind()
    assert sibling_pin.name == pin.name and sibling_pin != pin
    sibling_job = watcher.Watcher(sibling, lambda: proof)
    # Keep the service proof constant to isolate the project state check.
    old_job = watcher.Watcher(job.tracker, lambda: proof)
    assert sibling_job.registration(sibling_pin, BINDING) is None
    assert old_job.registration(pin, BINDING) is None
    monkeypatch.setattr(
        watcher, "pending", lambda _: pytest.fail("opened a foreign ledger")
    )
    with pytest.raises(ValueError):
        old_job.tick()


@pytest.mark.parametrize(
    "key", ["max_delivery_seats", "max_parallel_tasks", "start_admission"]
)
def test_dormant_local_project_cannot_grant_new_supervision(installed, tmp_path, key):
    import yaml

    job, _ = local_job(installed, tmp_path / "configs")
    file = job.tracker.config / "orchestration/orchestration.yml"
    rules = yaml.safe_load(file.read_bytes())
    capacity = {"max_delivery_seats": 1, "max_parallel_tasks": 1, "start_admission": 1}
    capacity[key] = 0
    rules["project"]["capacity"] = capacity
    file.write_text(yaml.safe_dump(rules))
    with pytest.raises(ValueError):
        authorize((job, job.tracker.current()))
    assert not (job.standing().folder / "DIRECT-SUPERVISION.json").exists()


def test_cli_authorization_reads_selected_files_without_publishing_changes(
    installed, tmp_path
):
    from kontor_fleet import __main__ as cli

    job, first = local_job(installed, tmp_path / "local")
    root = job.tracker.config
    proof = job.standing()
    (proof.folder / "DISABLED").touch()
    flags = [
        "--config-dir",
        str(root),
        "authorize-recovery",
        "--label",
        watches.LABEL,
        "--standing-sha256",
        proof.digest,
        "--binding-key",
        BINDING,
    ]
    policy = root / "orchestration/fleet.yml"
    policy.write_text(policy.read_text() + "\n# awaiting selection\n")
    with pytest.raises(ValueError):
        cli.run(cli._commands().parse_args(flags))
    assert job.tracker.selected() == first
    assert not (proof.folder / "DIRECT-SUPERVISION.json").exists()
    second = job.tracker.current()
    assert second != first
    token = cli.run(cli._commands().parse_args(flags))["digest"]
    (proof.folder / "DISABLED").unlink()
    assert job.registration(second, BINDING) == token
    tick = ["--config-dir", str(root), "tick", "--label", watches.LABEL]
    assert cli.run(cli._commands().parse_args(tick)) == []


class Lead:
    """A project whose lead seat comes from a roster that a synthetic Kontor activated."""

    def __init__(self, installed, root):
        roster = json.dumps(
            {"value": {"seats": [{"role_slot_id": "owner", "role": {"role_code": "DEV"}}]}}
        ).encode()
        self.roster = hashlib.sha256(roster).hexdigest()
        self.binding = f"leadership/{self.roster}/owner"
        self.realm = Path.home() / ".local/state/kontor/demo"
        (self.realm / "core-team-history").mkdir(parents=True, mode=0o700)
        (self.realm / f"core-team-history/{self.roster}.json").write_bytes(roster)
        self.config = configure(root, "LEAD")
        self.fleet = self.config / "orchestration/fleet.yml"
        policy = yaml.safe_load(self.fleet.read_text())
        chain = next(iter(policy["bindings"].values()))
        policy["bindings"] = {self.binding: chain, BINDING: chain}
        self.fleet.write_text(yaml.safe_dump(policy))
        self.delivery(codex="auto-review", claude="auto")
        self.project = Project(self.config)
        self.pin = self.project.bind()
        self.activate(self.pin)
        self.job = watcher.Watcher(
            self.project, installed[0].standing, schema=installed[0].schema
        )

    def delivery(self, **modes):
        (self.config / "orchestration/tooling.yml").write_text(yaml.safe_dump({
            "direct_delivery": dict(recovery_scope="fleet", activation_realm="demo",
                                    slot_roles={"owner": "DEV", "make": "DEV"}, modes=modes)
        }))

    def activate(self, pin, roster=None):
        policy = hashlib.sha256((pin / "orchestration/fleet.yml").read_bytes()).hexdigest()
        (self.realm / "fleet-activation.json").write_text(json.dumps(dict(
            schema_version=2, policy_hash=policy, core_team_revision_hash=roster or self.roster,
        )))

    def edit(self):
        self.fleet.write_text(self.fleet.read_text() + "\n# another approved chain\n")
        return self.project.current()

    def authorize(self):
        proof = self.job.standing()
        stop = proof.folder / "DISABLED"
        stop.touch()
        token = self.job.authorize(self.pin, proof.digest, (self.binding, BINDING))["digest"]
        stop.unlink()
        return token


@pytest.fixture
def lead(installed, tmp_path):
    return Lead(installed, tmp_path / "lead")


def test_approved_lead_stays_watched_after_a_fleet_change(lead):
    token = lead.authorize()
    register = lead.job.registration
    for _ in range(2):
        first, latest = lead.pin, lead.edit()
        # The lead waits for the activation. Other roles never depended on it.
        assert register(latest, lead.binding) is None
        assert register(first, lead.binding, retained=True) is None
        assert register(latest, BINDING) == token
        lead.activate(latest)
        for role in (lead.binding, BINDING):
            assert register(latest, role) == token
            assert register(first, role, retained=True) == token
            assert register(first, role) is None


def test_lead_needs_the_active_roster_and_the_approved_scope(lead):
    token = lead.authorize()
    register, first = lead.job.registration, lead.pin
    latest = lead.edit()
    lead.activate(latest, roster="c" * 64)
    assert register(latest, lead.binding) is None
    assert register(first, lead.binding, retained=True) is None
    lead.activate(latest)
    assert register(latest, lead.binding) == token
    lead.delivery(codex="auto-review", claude="auto", extra="write")
    wider = lead.project.current()
    lead.activate(wider)
    assert register(wider, lead.binding) is None and register(wider, BINDING) is None
    assert register(first, lead.binding, retained=True) == token


@pytest.mark.parametrize("change", ["binding", "modes"])
def test_retained_lead_work_never_exceeds_the_current_fleet(lead, change):
    token = lead.authorize()
    register, first = lead.job.registration, lead.pin
    lead.activate(lead.edit())
    assert register(first, lead.binding, retained=True) == token
    if change == "modes":
        lead.delivery(codex="auto-review")
    else:
        policy = yaml.safe_load(lead.fleet.read_text())
        del policy["bindings"][lead.binding]
        lead.fleet.write_text(yaml.safe_dump(policy))
    lead.activate(lead.project.current())
    assert register(first, lead.binding, retained=True) is None


def test_running_lead_work_is_followed_under_the_next_fleet(lead, monkeypatch):
    lead.authorize()
    monkeypatch.setattr(delivery, "BINDING", lead.binding)
    fixture = watches.enrolled.__wrapped__
    monkeypatch.setattr(watches, "authorize", lambda installed: None)
    for client in fixture((lead.job, lead.pin)):
        client.start()
        latest = lead.edit()
        lead.activate(latest)
        state = delivery.d._read_state(client.project, delivery.GOAL, observe=True)
        seat, info = dict(client.a["seat"]), dict(client.a["info"])
        client.a["info"]["Status"] = client.a["seat"]["status"] = "running"
        assert lead.job.tick() == [{"goal_id": delivery.GOAL, "status": "accepted"}]
        # A new route still needs the fleet that is active now.
        client.a["seat"].update(seat)
        client.a["info"].update(info)
        assert lead.job.tick()[0]["status"] == "held"
        assert client.calls.count("switch") == 0 and not client.sent
        assert delivery.d._read_state(client.project, delivery.GOAL, observe=True) == state


@pytest.mark.parametrize("installed", ["tracked", "local"], indirect=True)
@pytest.mark.parametrize("witnessed", ["HANDOFF", "CHECKPOINT"], indirect=True)
def test_running_work_keeps_its_accounts_after_a_host_change(installed, witnessed):
    job, _ = installed
    watches.lose_owner(witnessed)
    kept = witnessed.host.read_bytes()
    witnessed.host.write_bytes(kept + b"\n# another account\n")
    assert witnessed.deliver(observe=True)["status"] == "checkpoint"
    job.tick()
    job.tick()
    assert witnessed.calls.count("switch") + len(witnessed.sent) == 1
    copies = list((Path.home() / ".local/state/kontor/guidance/hosts").glob("*/*"))
    assert [copy.read_bytes() for copy in copies] == [kept]
    assert not copies[0].stat().st_mode & 0o277
    (request,) = apply._open_jobs(witnessed.project)
    assert request["goal_id"] == delivery.GOAL and Path(request["host"]).samefile(copies[0])


def test_changed_host_copy_or_another_host_file_never_matches(installed, witnessed, tmp_path):
    job, _ = installed
    watches.lose_owner(witnessed)
    other = tmp_path / "other-host.yml"
    other.write_bytes(witnessed.host.read_bytes() + b"\n# someone else's accounts\n")
    with patch.object(witnessed, "host", other), pytest.raises(ValueError):
        witnessed.deliver(observe=True)
    (copy,) = (Path.home() / ".local/state/kontor/guidance/hosts").glob("*/*")
    copy.chmod(0o600)
    copy.write_bytes(copy.read_bytes() + b"\n# changed\n")
    assert job.tick()[0]["status"] == "held"
    assert not witnessed.sent and "switch" not in witnessed.calls


@pytest.fixture
def released(installed, enrolled, monkeypatch):
    """Repeat a running order as its owner, after the selected settings changed."""
    from kontor_fleet import __main__ as cli

    job, first = installed
    monkeypatch.setattr(cli, "_watch_owner", lambda *_: job)
    enrolled.start()

    def repeat(file="workflow-pack.yml", change=lambda text: "schema: synthetic/release@2\n"):
        path = job.tracker.config / "orchestration" / file
        path.write_text(change(path.read_text() if path.exists() else ""))
        try:
            result = cli.run(cli._commands().parse_args([
                "--config-dir", str(job.tracker.config), "dispatch", "--label", watches.LABEL,
                "--binding-key", BINDING, "--host-file", str(enrolled.host),
                "--assignment", str(enrolled.assignment), "--placement", str(enrolled.place),
                "--excluded-vendor", "excluded"]))
        finally:
            assert job.tracker.selected() != first
        assert result["snapshot"] == first.name
        return result

    return enrolled, repeat


def newer(text):
    return text + "\n# newer policy\n"


@pytest.mark.parametrize("installed", ["local"], indirect=True)
@pytest.mark.parametrize("change", [(), ("fleet.yml", newer)], ids=["release", "fleet"])
def test_running_work_stays_reachable_after_a_release(released, change):
    client, repeat = released
    client.a["rows"][-1]["text"] = "Done."
    before = delivery.d._read_state(client.project, delivery.GOAL, observe=True)
    assert repeat(*change)["phase"] == "accepted"
    assert not client.sent and not client.calls
    assert delivery.d._read_state(client.project, delivery.GOAL, observe=True) == before


@pytest.mark.parametrize("installed", ["local"], indirect=True)
def test_running_work_may_change_its_account_after_a_release(released):
    client, repeat = released
    repeat()
    assert client.calls.count("switch") == 1


@pytest.mark.parametrize("installed", ["local"], indirect=True)
@pytest.mark.parametrize("change,reason", [
    ("permission", "cannot supervise this assignment"),
    ("unsent", "original assignment, owner and pin"),
    ("assignment", "original assignment, owner and pin"),
    ("foreign", "No such file"),
    ("fleet", None),
])
def test_an_older_snapshot_gives_running_work_no_new_right(released, installed, change, reason):
    client, repeat = released
    args = ()
    if change == "fleet":
        args = ("fleet.yml", newer)
    elif change == "permission":
        args = ("tooling.yml", lambda text: text.replace("native_switch_bindings:", "omitted:"))
    elif change == "assignment":
        job = json.loads(client.assignment.read_text())
        client.assignment.write_text(json.dumps(dict(job, brief=job["brief"] + " Also more.")))
    else:
        with delivery.d.guidance._history(client.project) as db:
            if change == "unsent":
                db.execute("UPDATE dispatch SET body=json_set(body,'$.phase','placing')")
            else:
                db.execute("UPDATE supervised SET request=json_set(request,'$.config',?)",
                           (str(installed[1].with_name("0" * 64)),))
    if reason:
        with pytest.raises((ValueError, OSError), match=reason):
            repeat(*args)
    else:
        assert repeat(*args)["status"] == "held"
    assert not client.sent and "switch" not in client.calls

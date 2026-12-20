"""Local project supervision with the same stopped-job and ownership checks as Git."""

import json
import shutil

import pytest

from test_fleet_project import configure
import test_fleet_watcher as watches
from test_fleet_watcher import BINDING, authorize
from kontor_fleet import watcher
from kontor_fleet.project import Project


world = watches.world
installed = watches.installed


def local_job(installed, root, *, shared=None):
    host, template = installed
    folder = configure(root, "LOCAL")
    shutil.copyfile(
        template / "orchestration/tooling.yml",
        folder / "orchestration/tooling.yml",
    )
    project = Project(folder)
    pin = project.bind(shared=shared)
    return watcher.Watcher(project, host.standing), pin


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
    installed, tmp_path, monkeypatch
):
    from kontor_fleet import __main__ as cli

    job, first = local_job(installed, tmp_path / "local")
    root = job.tracker.config
    proof = job.standing()
    (proof.folder / "DISABLED").touch()
    monkeypatch.setattr(watcher, "LaunchAgent", lambda label: job.standing)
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

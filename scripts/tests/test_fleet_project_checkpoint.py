"""The portable command uses the selected project's own checkpoint and policy."""

import errno
import json
import os
import stat
import sys
import uuid
from pathlib import Path

import pytest
import yaml

from test_fleet_project import configure, git
from kontor_fleet.__main__ import main
from kontor_fleet.project import Project


def settings(config, key):
    configure(config, key)
    file = config / "orchestration/orchestration.yml"
    doc = yaml.safe_load(file.read_text())
    doc["project"].update(
        supervision="rules/owner.yml",
        tracker=dict(project_key=key, key_pattern=rf"^{key}-[1-9][0-9]*$"),
    )
    file.write_text(yaml.safe_dump(doc))
    (config / "rules").mkdir()
    (config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: initial\n")
    return config


def enroll(config, key):
    p = Project(settings(config, key))
    p.bind()
    return p


@pytest.fixture
def pair(tmp_path, monkeypatch, capsys):
    base = tmp_path.resolve()
    monkeypatch.setenv("XDG_STATE_HOME", str(base))
    a = enroll(base / "first/settings", "SAMPLE")
    b = enroll(base / "unrelated/group/second", "DEMO")
    plan = base / "plan.md"
    plan.write_text("Orchestration: paseo\n")
    identity = ["--owner", str(uuid.uuid4()), "--session", str(uuid.uuid4())]

    def call(p, epic, op="inspect", *args, ok=True, foreign=False):
        actor = (
            ["--owner", str(uuid.uuid4()), "--session", str(uuid.uuid4())] if foreign else identity
        )
        words = [
            "kontor_fleet",
            "--config-dir",
            str(p.config),
            "checkpoint",
            "--epic",
            epic,
            op,
            *actor,
        ]
        if op in {"init", "rebind"}:
            words.extend(["--plan", str(plan), "--authority", "test grant"])
        monkeypatch.setattr(sys, "argv", [*words, *args])
        code = main()
        response = json.loads(capsys.readouterr().out)
        assert code == int(not ok), response
        if ok:
            assert response["ok"] is True
        return response

    return a, b, call


def test_projects_cannot_select_each_others_state_or_profile(pair, tmp_path):
    a, b, call = pair
    one = call(a, "SAMPLE-12", "init")
    two = call(b, "DEMO-12", "init")
    assert one["checkpoint"]["bindings"]["profile"] == str(a.selected() / "rules/owner.yml")
    assert two["checkpoint"]["bindings"]["profile"] == str(b.selected() / "rules/owner.yml")
    for wrong in ("DEMO-12", "../SAMPLE-12", "SAMPLE-02", "SAMPLE-0", "SAMPLE-1/child"):
        call(a, wrong, "init", ok=False)
    for option in ("--state", "--sta", "--profile", "--pro", "--epic"):
        call(b, "DEMO-22", "init", option, str(tmp_path / "forged"), ok=False)
    assert not (tmp_path / "forged").exists()
    assert call(a, "SAMPLE-12")["digest"] == one["digest"]
    assert call(b, "DEMO-12")["digest"] == two["digest"]


def test_settlement_retry_and_config_change_keep_prior_profile_until_rebind(pair, tmp_path):
    a, _, call = pair
    first = call(a, "SAMPLE-7", "init")
    data = tmp_path / "data.json"
    data.write_text(json.dumps(dict(summary="keep existing work")))
    args = ("--expected-revision", "0", "--event-id", "one", "--data", str(data))
    settled = call(a, "SAMPLE-7", "settle", *args)
    assert call(a, "SAMPLE-7", "settle", *args)["digest"] == settled["digest"]
    before = first["checkpoint"]["bindings"]
    (a.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: second\n")
    fresh = call(a, "SAMPLE-8", "init")
    assert fresh["checkpoint"]["bindings"] != before
    assert call(a, "SAMPLE-7")["checkpoint"]["bindings"] == before
    current = call(a, "SAMPLE-7", "rebind", "--expected-revision", "1", "--event-id", "update")
    assert current["checkpoint"]["bindings"] == fresh["checkpoint"]["bindings"]
    assert current["checkpoint"]["revision"] == 2
    assert current["checkpoint"]["data"]["summary"] == "keep existing work"


@pytest.mark.parametrize(
    "case",
    [
        "tracker",
        "project_key",
        "key_pattern",
        "bad_pattern",
        "supervision",
        "missing_file",
        "empty",
        "list",
        "yaml",
        "version",
    ],
)
def test_bad_profile_neither_moves_selection_nor_prevents_a_corrected_retry(pair, case):
    p, _, call = pair
    first = call(p, "SAMPLE-4", "init")
    pin = p.selected()
    entry = p.config / "orchestration/orchestration.yml"
    before = entry.read_bytes()
    profile = p.config / "rules/owner.yml"
    doc = yaml.safe_load(before)
    if case in {"tracker", "supervision"}:
        del doc["project"][case]
    elif case in {"project_key", "key_pattern"}:
        del doc["project"]["tracker"][case]
    elif case == "bad_pattern":
        doc["project"]["tracker"]["key_pattern"] = "["
    elif case == "missing_file":
        profile.unlink()
    else:
        profile.write_text(
            {"empty": "", "list": "[]", "yaml": "broken: [", "version": "schema_version: true"}[
                case
            ]
        )
    entry.write_text(yaml.safe_dump(doc))
    response = call(p, "SAMPLE-5", "init", ok=False)
    assert response["ok"] is False and response["code"] and response["error"]
    assert response["refusal_logged"] is False
    assert not (p.state / "checkpoints/SAMPLE-5/checkpoint.json").exists()
    assert p.selected() == pin
    assert call(p, "SAMPLE-4")["digest"] == first["digest"]
    entry.write_bytes(before)
    profile.write_text("schema_version: 1\nprofile_id: corrected\n")
    call(p, "SAMPLE-5", "init")
    assert p.selected() != pin
    assert call(p, "SAMPLE-4")["digest"] == first["digest"]


def test_shared_fleet_changes_keep_active_profiles_and_correct_bad_selection(pair):
    from kontor_fleet.project import _fleet

    a, _, call = pair
    base = a.config.parents[1]
    shared = base / "shared.yml"
    shared.write_bytes(_fleet(a.config).read_bytes())
    projects = [Project(settings(base / key, key)) for key in ("LEFT", "RIGHT")]
    for p in projects:
        p.bind(shared=shared)
        call(p, p.config.name + "-1", "init")
    prior = [p.selected() for p in projects]
    shared.write_bytes(shared.read_bytes() + b"# fleet update\n")
    for p, pin in zip(projects, prior, strict=True):
        call(p, p.config.name + "-2", "init")
        assert p.selected() != pin
        assert _fleet(p.selected()).read_bytes() == shared.read_bytes()
        original = call(p, p.config.name + "-1")["checkpoint"]
        assert original["bindings"]["profile"] == str(pin / "rules/owner.yml")
    left, right = projects
    steady = right.selected()
    owner = left.config / "rules/owner.yml"
    owner.write_text("[]")
    left.current()  # Another consumer only validated its own fleet requirements.
    owner.write_text("schema_version: 1\nprofile_id: repaired\n")
    call(left, "LEFT-3", "init")
    assert right.selected() == steady


def test_pruned_retained_profile_never_substitutes_the_latest_one(pair):
    p, _, call = pair
    call(p, "SAMPLE-4", "init")
    original = p.selected()
    (p.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: next\n")
    current = call(p, "SAMPLE-5", "init")
    original.rename(original.with_name("offline"))
    result = call(p, "SAMPLE-4", ok=False)
    assert result["ok"] is False and result["code"] and not result["refusal_logged"]
    assert call(p, "SAMPLE-5")["digest"] == current["digest"]


def test_project_and_tracker_must_agree_and_profile_stays_pinned(pair):
    a, b, call = pair
    selected = a.selected()
    call(a, "SAMPLE-2", "init")
    source = b.config / "orchestration/orchestration.yml"
    doc = yaml.safe_load(source.read_text())
    doc["project"]["tracker"]["project_key"] = "OTHER"
    source.write_text(yaml.safe_dump(doc))
    call(b, "DEMO-12", "init", ok=False)
    profile = Path(selected / "rules/owner.yml")
    profile.chmod(0o600)
    profile.write_text("schema_version: 1\nprofile_id: altered\n")
    call(a, "SAMPLE-2", ok=False)


def test_unique_project_epic_owner_and_session(pair, monkeypatch):
    a, b, _ = pair
    base = [
        "tool",
        "--config-dir",
        str(a.config),
        "checkpoint",
        "--epic",
        "SAMPLE-32",
        "init",
        "--owner",
        str(uuid.uuid4()),
        "--session",
        str(uuid.uuid4()),
        "--authority",
        "test",
        "--plan",
        str(a.config.parents[1] / "plan.md"),
    ]
    for index, extra in (
        (1, ["--config-dir", str(b.config)]),
        (1, ["--con=" + str(b.config)]),
        (4, ["--epic", "SAMPLE-34"]),
        (4, ["--e=SAMPLE-35"]),
        (7, ["--owner", str(uuid.uuid4())]),
        (7, ["--session=" + str(uuid.uuid4())]),
        (7, ["--own=" + str(uuid.uuid4())]),
    ):
        monkeypatch.setattr(sys, "argv", base[:index] + extra + base[index:])
        try:
            assert main() == 1
        except SystemExit as error:
            assert error.code == 2
    assert not (a.state / "checkpoints").exists()
    assert not (b.state / "checkpoints").exists()


def test_interrupted_initialization_restores_only_the_exact_first_intent(pair, monkeypatch):
    from kontor_fleet import tpm_supervision as t

    a, _, call = pair
    publish = t.replace_private

    def stop(root, name, raw):
        assert name == "checkpoint.json"
        raise SystemExit(77)

    with monkeypatch.context() as m:
        m.setattr(t, "replace_private", stop)
        with pytest.raises(SystemExit):
            call(a, "SAMPLE-9", "init")
    folder = a.state / "checkpoints/SAMPLE-9"
    (history,) = folder.glob("history-*.json")
    saved = history.read_bytes()
    (a.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: changed\n")
    call(a, "SAMPLE-3", "init")
    call(a, "SAMPLE-9", "init", foreign=True, ok=False)
    assert list(folder.glob("history-*.json")) == [history]
    assert not (folder / "checkpoint.json").exists()
    assert call(a, "SAMPLE-9", "init")["digest"] == t.digest(saved)
    assert (folder / "checkpoint.json").read_bytes() == saved
    assert t.replace_private == publish


@pytest.mark.parametrize("tracked", [False, True])
def test_refused_rebind_of_an_open_review_cannot_publish_a_fleet_change(pair, tmp_path, tracked):
    p, _, call = pair
    root = tmp_path.resolve()
    if tracked:
        repo = root / "upstream"
        config = settings(repo / "config", "SAMPLE2")
        git(repo, "init", "-q", "-b", "master")
        git(repo, "add", "config")
        git(repo, "commit", "-qm", "enroll")
        git(root, "clone", "-q", str(repo), "consumer")
        p = Project(root / "consumer/config")
        p.bind(repo=root / "consumer")
    else:
        config = p.config
    key = "SAMPLE2" if tracked else "SAMPLE"
    epic = key + "-5"
    initial = call(p, epic, "init")
    assignment = root / "assignment.json"
    assignment.write_text(
        json.dumps(
            dict(
                task=key + "-6",
                operation="check",
                generation=1,
                gate="direct-review",
                reviewer=dict(native_id=str(uuid.uuid4()), placement_id="review"),
                request_key="first",
                input_sha256="a" * 64,
                original_base_head="1" * 40,
                original_base_tree="2" * 40,
                reviewed_head="3" * 40,
                reviewed_tree="4" * 40,
                packet_sha256="b" * 64,
            )
        )
    )
    waiting = call(
        p,
        epic,
        "settle",
        "--expected-revision",
        "0",
        "--expected-digest",
        initial["digest"],
        "--event-id",
        "bind",
        "--review-bind",
        str(assignment),
    )
    pin = p.selected()
    fleet = config / "orchestration/fleet.yml"
    fleet.write_text(fleet.read_text() + "\n# new approved order\n")
    if tracked:
        git(repo, "commit", "-qam", "approved change")
    rejected = call(p, epic, "rebind", "--event-id", "move", "--expected-revision", "1", ok=False)
    assert "direct review obligation" in rejected["error"]
    assert call(p, epic)["digest"] == waiting["digest"]
    assert p.selected() == pin
    call(p, key + "-7", "init")
    assert p.selected() != pin
    assert call(p, epic)["digest"] == waiting["digest"]


def test_checkpoint_precedes_selection_and_recovers_after_interruption(pair, monkeypatch):
    from kontor_fleet import tracking

    p, _, call = pair
    first = call(p, "SAMPLE-4", "init")
    prior = p.selected()
    (p.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: successor\n")
    args = ("rebind", "--event-id", "admit", "--expected-revision", "0")

    def stop(target, candidate):
        assert target == p.selector and candidate != prior
        raise SystemExit(91)

    with monkeypatch.context() as fault:
        fault.setattr(tracking, "write_selection", stop)
        with pytest.raises(SystemExit, match="91"):
            call(p, "SAMPLE-4", *args)
    assert p.selected() == prior
    saved = call(p, "SAMPLE-4")
    assert saved["checkpoint"]["revision"] == 1
    assert saved["checkpoint"]["parent_digest"] == first["digest"]
    replay = call(p, "SAMPLE-4", *args)
    assert replay["duplicate"] and replay["digest"] == saved["digest"]
    assert p.selected() == prior
    next_epic = call(p, "SAMPLE-5", "init")
    assert p.selected() != prior
    assert next_epic["checkpoint"]["bindings"] == saved["checkpoint"]["bindings"]


@pytest.mark.parametrize("op", ["init", "rebind"])
@pytest.mark.parametrize("after_replace", [False, True])
def test_selector_io_error_does_not_refuse_a_committed_checkpoint(
    pair, monkeypatch, op, after_replace
):
    from kontor_fleet import tracking

    project, _, call = pair
    args = ()
    if op == "rebind":
        call(project, "SAMPLE-4", "init")
        args = ("--event-id", "admit", "--expected-revision", "0")
    prior = project.selected()
    (project.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: future\n")
    write = tracking.write_selection

    def interrupted(target, candidate):
        assert target == project.selector and candidate != prior
        if after_replace:
            write(target, candidate)
        raise OSError("publication interrupted")

    with monkeypatch.context() as fault:
        fault.setattr(tracking, "write_selection", interrupted)
        committed = call(project, "SAMPLE-4", op, *args)
    assert committed["project_selection"] == "unconfirmed"
    assert committed["delivery_effects_allowed"] is False
    assert (project.selected() != prior) == after_replace
    saved = call(project, "SAMPLE-4")
    assert committed["digest"] == saved["digest"]
    if op == "rebind":
        replay = call(project, "SAMPLE-4", op, *args)
        assert replay["duplicate"] and replay["digest"] == saved["digest"]
    assert (
        call(project, "SAMPLE-5", "init")["checkpoint"]["bindings"]
        == saved["checkpoint"]["bindings"]
    )


@pytest.mark.parametrize("op", ["init", "rebind"])
def test_real_selector_directory_flush_failure_returns_unconfirmed_checkpoint(
    pair, monkeypatch, op
):
    from kontor_fleet import tracking

    project, _, call = pair
    args = ()
    if op == "rebind":
        call(project, "SAMPLE-4", "init")
        args = ("--event-id", "admit", "--expected-revision", "0")
    prior = project.selected()
    (project.config / "rules/owner.yml").write_text(
        "schema_version: 1\nprofile_id: future\n"
    )
    real_fsync = os.fsync
    fired = False

    def fail_selector_directory_flush(fd):
        nonlocal fired
        if (
            not fired
            and stat.S_ISDIR(os.fstat(fd).st_mode)
            and project.selector.exists()
            and project.selector.read_text().strip() != str(prior)
        ):
            fired = True
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_selector_directory_flush)
        committed = call(project, "SAMPLE-4", op, *args)
    assert fired
    assert committed["ok"] is True
    assert committed["project_selection"] == "unconfirmed"
    assert committed["delivery_effects_allowed"] is False
    saved = call(project, "SAMPLE-4")
    assert committed["digest"] == saved["digest"]
    assert "project_selection" not in saved
    assert project.selected() != prior
    if op == "rebind":
        replay = call(project, "SAMPLE-4", op, *args)
        assert replay["duplicate"] and replay["digest"] == saved["digest"]


def test_non_publication_selection_error_is_not_an_unconfirmed_checkpoint(
    pair, monkeypatch
):
    from kontor_fleet import tracking

    project, _, call = pair
    prior = project.selected()
    (project.config / "rules/owner.yml").write_text(
        "schema_version: 1\nprofile_id: future\n"
    )

    def refuse(*args):
        raise tracking.SelectionError("selector refused")

    with monkeypatch.context() as local:
        local.setattr(tracking, "write_selection", refuse)
        response = call(project, "SAMPLE-4", "init", ok=False)
    assert response["ok"] is False
    assert response.get("project_selection") != "unconfirmed"
    assert "selector refused" in response["error"]
    assert project.selected() == prior


def test_failed_init_leaves_the_selected_fleet_untouched(pair, tmp_path):
    p, _, call = pair
    pin = p.selected()
    (p.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: later\n")
    plan = tmp_path.resolve() / "plan.md"
    plan.write_text("Orchestration: kontor\n")
    call(p, "SAMPLE-8", "init", ok=False)
    assert p.selected() == pin
    plan.write_text("Orchestration: paseo\n")
    call(p, "SAMPLE-8", "init")
    assert p.selected() != pin


def test_foreign_rebind_cannot_refresh_selector_or_write_into_foreign_journal(pair):
    a, _, call = pair
    call(a, "SAMPLE-21", "init")
    pin = a.selected()
    (a.config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: changed\n")
    call(
        a,
        "SAMPLE-21",
        "rebind",
        "--event-id",
        "change",
        "--expected-revision",
        "0",
        foreign=True,
        ok=False,
    )
    assert a.selected() == pin
    base = a.state / "checkpoints"
    folder = base / "SAMPLE-22"
    (base / "SAMPLE-21").rename(folder)
    old = {p.name: p.read_bytes() for p in folder.iterdir()}
    call(a, "SAMPLE-22", "init", ok=False)
    assert {p.name: p.read_bytes() for p in folder.iterdir()} == old


def test_plan_surface_recognizes_rendered_summary_and_refuses_mixed_plans(pair):
    p, _, call = pair
    plan = p.config.parents[1] / "plan.md"
    doc = "---\norchestration: paseo\n---\n**Orchestration:** paseo\nOrchestration: paseo\n"
    plan.write_text(doc + "See also \x60orchestration: paseo\x60 for the example.\n")
    call(p, "SAMPLE-17", "init")
    for invalid in (
        "Orchestration: paseo2",
        "orchestration: kontor",
        "**Orchestration:** kontor-governed",
    ):
        plan.write_text(doc + invalid + "\n")
        call(p, "SAMPLE-18", "init", ok=False)


def test_nested_profile_name_and_exact_rebind_replay(pair):
    p, _, call = pair
    folder = p.config / "rules" / ("a" * 40)
    folder.mkdir()
    (p.config / "rules/owner.yml").rename(folder / "owner.yml")
    file = p.config / "orchestration/orchestration.yml"
    doc = yaml.safe_load(file.read_text())
    doc["project"]["supervision"] = "rules/" + folder.name + "/owner.yml"
    file.write_text(yaml.safe_dump(doc))
    call(p, "SAMPLE-19", "init")
    call(p, "SAMPLE-19")
    args = ("rebind", "--expected-revision", "0", "--event-id", "refresh")
    before = call(p, "SAMPLE-19", *args)
    (folder / "owner.yml").write_text("schema_version: 1\nprofile_id: changed\n")
    assert call(p, "SAMPLE-19", *args)["digest"] == before["digest"]


def test_profile_substitution_before_publication_cannot_commit(pair, monkeypatch):
    from kontor_fleet import tpm_supervision as t

    p, _, call = pair
    initialize = t.initialize

    def change(root, request):
        path = Path(request.profile)
        path.chmod(0o600)
        path.write_text("schema_version: 1\nprofile_id: changed\n")
        return initialize(root, request)

    monkeypatch.setattr(t, "initialize", change)
    call(p, "SAMPLE-20", "init", ok=False)
    assert not (p.state / "checkpoints/SAMPLE-20/checkpoint.json").exists()


def test_tracked_master_updates_new_epics_while_old_ones_stay_pinned(pair, tmp_path):
    _, _, call = pair
    base = tmp_path.resolve()
    repo = base / "team"
    config = settings(repo / "nested/config", "ORG")
    git(repo, "init", "-q", "-b", "master")
    git(repo, "add", "nested/config")
    git(repo, "commit", "-qm", "initial owner")
    checkout = base / "consumer"
    git(base, "clone", "-q", str(repo), str(checkout))
    p = Project(checkout / "nested/config")
    before = p.bind(repo=checkout)
    first = call(p, "ORG-10", "init")
    local = p.config / "rules/owner.yml"
    local.write_text("schema_version: 1\nprofile_id: unpublished\n")
    (config / "rules/owner.yml").write_text("schema_version: false\n")
    git(repo, "commit", "-qam", "malformed upstream profile")
    bad = call(p, "ORG-11", "init", ok=False)
    assert bad["ok"] is False and bad["code"] and not bad["refusal_logged"]
    assert p.selected() == before
    assert call(p, "ORG-10")["digest"] == first["digest"]
    (config / "rules/owner.yml").write_text("schema_version: 1\nprofile_id: approved\n")
    git(repo, "commit", "-qam", "change owner")
    second = call(p, "ORG-11", "init")
    assert p.selected() != before
    assert second["checkpoint"]["bindings"]["profile"] == str(p.selected() / "rules/owner.yml")
    assert Path(second["checkpoint"]["bindings"]["profile"]).read_text().endswith("approved\n")
    assert call(p, "ORG-10")["digest"] == first["digest"]
    assert local.read_text().endswith("unpublished\n")

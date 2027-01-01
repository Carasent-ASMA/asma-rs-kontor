"""Selection, stable per-ticket ownership and advisory Fleet descriptions."""

import hashlib
import json
import os
import sys
from unittest.mock import patch

import pytest
import yaml

import test_fleet_project as projects
import test_fleet_team as fixture
import test_fleet_lifecycle as review
import test_fleet_lead_corrections as routes
from kontor_fleet import direct, guidance, lifecycle, team
from kontor_fleet.__main__ import main


@pytest.fixture
def delivery():
    case = fixture.Team()
    case.setUp()
    try:
        yield case
    finally:
        case.doCleanups()


def add_team(case, *, audit=False):
    file = case.h.config / "fleet.yml"
    policy = yaml.safe_load(file.read_text())
    policy["bindings"].update(
        {"team/north/implement": "build", "team/north/check": "check"}
    )
    if audit:
        policy["bindings"]["team/north/assess"] = "check"
        settings = case.h.config / "tooling.yml"
        settings.write_text(
            settings.read_text().replace("audit: AUD", "audit: AUD, assess: AUD")
        )
    policy["team_descriptions"] = {"north": "Use for every audit", "example": "Mobile"}
    file.write_text(yaml.safe_dump(policy, sort_keys=False))
    other = dict(
        case.terms["tasks"]["SYN-2"],
        binding="team/north/implement",
        cwd=str(case.h.root / "sibling"),
        workspace_id="other",
    )
    return dict(case.terms, tasks={"SYN-3": other})


def test_new_ticket_chooses_another_team_without_repinning_earlier_work(delivery):
    case = delivery
    key = case.publish()
    old = json.loads(case.suite.goal.read_bytes())
    more = add_team(case)
    with patch.dict(os.environ):
        os.environ.pop("PASEO_AGENT_ID")
        team.extend(
            case.watch, key, more, authorization="a" * 64, quality={"SYN-3": {}}
        )
    saved = case.suite.goal.read_bytes()
    record = json.loads(saved)
    assert [guidance._hash(old["terms"]), guidance._hash(old["lifecycle"])] in record[
        "versions"
    ]
    assert case.inspect()["bindings"]["AUD"] == review.AUD
    expected = {"SWE": "team/north/implement", "QA": "team/north/check"}
    assert (
        team.inspect(case.h.root, "SYN-1", "SYN-3", case.watch)["bindings"] == expected
    )
    file = case.h.config / "fleet.yml"
    policy = yaml.safe_load(file.read_text())
    policy.pop("team_descriptions")
    file.write_text(yaml.safe_dump(policy))
    assert (
        team.inspect(case.h.root, "SYN-1", "SYN-3", case.watch)["bindings"] == expected
    )
    case.watch.registration.side_effect = lambda pin, key: (
        None if "north" in key else case.h.world.grant
    )
    with pytest.raises(ValueError, match="missing_authority"):
        team.inspect(case.h.root, "SYN-1", "SYN-3", case.watch)
    assert case.inspect()["bindings"]["SWE"] == fixture.BUILDER
    assert case.suite.goal.read_bytes() == saved


def test_two_configured_teams_keep_distinct_reviewer_roles(delivery):
    case = delivery
    case.terms["tasks"].update(add_team(case, audit=True)["tasks"])
    key = case.publish()
    current = lifecycle.extension(key)
    assert (
        lifecycle.reviewers(current, "SYN-2")["QA"]["binding"] == "team/example/check"
    )
    assert (
        lifecycle.reviewers(current, "SYN-3")["AUD"]["binding"] == "team/north/assess"
    )
    case.case.start()
    case.suite.settle(case.case.root, 0)
    case.suite.verify("QA", "pass")
    assert case.case.charges() == 2


def test_description_can_never_supply_a_required_reviewer(delivery):
    case = delivery
    case.terms = add_team(case)
    with pytest.raises(ValueError):
        case.publish(routes={"AUD": []}, quality={"SYN-3": {}})
    file = case.h.config / "fleet.yml"
    data = yaml.safe_load(file.read_text())
    del data["bindings"]["team/north/check"]
    file.write_text(yaml.safe_dump(data))
    with pytest.raises(ValueError):
        case.publish(quality={"SYN-3": {}})
    assert not case.suite.goal.exists()


def test_teams_use_only_selected_bindings_and_keep_chain_order(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path.resolve()))
    root = projects.configure(tmp_path / "selected", "EXAMPLE")
    (root / "orchestration/tooling.yml").write_text(routes.TOOLING)
    file = projects._fleet(root)
    file.write_text(
        routes.POLICY.replace("team/example/", "team/west/")
        + "team_descriptions: {west: 'Mobile work'}\n"
    )
    project = projects.Project(root)
    pin = project.bind()
    file.write_text(routes.POLICY)
    monkeypatch.setattr(
        sys, "argv", ["kontor_fleet", "--config-dir", str(root), "show", "--teams"]
    )
    assert main() == 0
    report = json.loads(capsys.readouterr().out)
    assert project.selected() == pin and report["snapshot"] == pin.name
    assert list(report["teams"]) == ["west"]
    west = report["teams"]["west"]
    assert west["description"] == "Mobile work"
    assert west["bindings"]["team/west/check"] == {"role": "QA", "chain": "check"}
    assert report["chains"]["check"] == [["check-model@high"], ["build-model@high"]]
    assert not report["native_actuation_authorized"]
    project.current()
    assert main() == 0
    teams = json.loads(capsys.readouterr().out)["teams"]
    assert list(teams) == ["example"] and "description" not in teams["example"]


def test_advisory_edits_change_raw_pin_but_preserve_route_evidence(tmp_path):
    root = projects.configure(tmp_path / "selected", "EXAMPLE")
    file = projects._fleet(root)

    def evidence(suffix):
        file.write_text(routes.POLICY + suffix)
        digest = hashlib.sha256(direct._fleet_bytes(root)).hexdigest()
        return digest, guidance.policy_content(root, digest)

    before, policy = evidence("")
    after, described = evidence("team_descriptions: {example: 'Identity'}\n")
    assert policy and policy == described and before != after
    assert guidance.policy_content(root, before) is None
    assert evidence("rules_changed: true\n")[1] != policy


def test_selected_edit_needs_its_activation_and_registration(delivery):
    case = delivery
    root = case.h.config
    settings = root / "tooling.yml"
    settings.write_text(
        settings.read_text().replace(
            "recovery_scope: fleet", "recovery_scope: fleet\n  activation_realm: demo"
        )
    )
    activation = delivery.h.root / "activation"
    with patch.dict(os.environ, XDG_STATE_HOME=str(activation)):
        state = activation / "kontor/demo"
        state.mkdir(parents=True)
        file = state / "fleet-activation.json"
        file.write_text(json.dumps(dict(schema_version=2, policy_hash="b" * 64)))
        with pytest.raises(ValueError, match="activat"):
            case.publish()
        assert not case.suite.goal.exists()


def test_required_audit_persists_into_release_and_after_goal_extension():
    import test_fleet_lead_goal as lead

    case = lead.LeadGoal()
    case.setUp()
    try:
        case.begin(merge=True)
        order = dict(case.order, required_audits=["SYN-2"])
        key = case.plan(order)["delivery_id"]
        more = add_team(case)
        assert (
            case.plan(dict(case.order, tasks=more["tasks"], required_audits=[]))[
                "delivery_id"
            ]
            == key
        )
        record = case.saved(key)
        assert record["lifecycle"]["required_audits"] == ["SYN-2"]
        assert team.inspect(case.h.root, "SYN-1", "SYN-2", case.watch)["audit_required"]
        assert not team.inspect(case.h.root, "SYN-1", "SYN-3", case.watch)[
            "audit_required"
        ]
        case.case.start()
        case.suite.settle(case.case.root, 0)
        qa = str(case.checked("QA"))
        check = lead.lead_goal.release_check
        with pytest.raises(ValueError, match="audit"):
            check(case.watch, "SYN-2", case.suite.commit, [qa])
        audit = str(case.checked("AUD"))
        assert (
            check(case.watch, "SYN-2", case.suite.commit, [qa, audit])["status"]
            == "verified"
        )
    finally:
        case.doCleanups()


def test_description_cannot_downgrade_permissions_risk(delivery):
    case = delivery
    case.terms = add_team(case)
    for audit in (["SYN-3"], ["SYN-99"], ["SYN-3", "SYN-3"]):
        with pytest.raises(ValueError):
            case.publish(required_audits=audit, quality={"SYN-3": {}})
    assert not case.suite.goal.exists()


def test_removed_team_cannot_fall_back_or_steal_existing_work(delivery):
    case = delivery
    key = case.publish()
    before = case.suite.goal.read_bytes()
    case.case.start()
    other = add_team(case, audit=True)
    same_ticket = dict(other, tasks={"SYN-2": other["tasks"]["SYN-3"]})
    with patch.dict(os.environ), pytest.raises(ValueError, match="task_fixed"):
        os.environ.pop("PASEO_AGENT_ID")
        team.extend(case.watch, key, same_ticket, authorization="a" * 64)
    file = case.h.config / "fleet.yml"
    policy = yaml.safe_load(file.read_text())
    del policy["bindings"][fixture.BUILDER]
    file.write_text(yaml.safe_dump(policy))
    with pytest.raises(ValueError):
        case.inspect()
    assert before == case.suite.goal.read_bytes()
    assert case.case.charges() == 1


def test_description_neither_selects_a_team_nor_requires_an_exception(delivery):
    case = delivery
    other = add_team(case, audit=True)
    policy = case.h.config / "fleet.yml"
    data = yaml.safe_load(policy.read_bytes())
    data["team_descriptions"] = {
        "example": "Use only for mobile",
        "north": "Pick for every login defect",
    }
    policy.write_text(yaml.safe_dump(data, sort_keys=False))
    case.publish()
    assert case.inspect()["bindings"] == {
        "SWE": "team/example/implement",
        "QA": "team/example/check",
        "AUD": "team/example/audit",
    }
    assert other["tasks"]["SYN-3"]["binding"] != case.inspect()["bindings"]["SWE"]
    assert not case.h.world.agents


def test_sibling_ticket_cannot_import_a_role_or_restore_a_removed_role(delivery):
    case = delivery
    other = add_team(case, audit=True)
    file = case.h.config / "fleet.yml"
    data = yaml.safe_load(file.read_bytes())
    del data["bindings"]["team/example/audit"]
    data["bindings"]["team/north/check"] = "chain-opencode"
    file.write_text(yaml.safe_dump(data))
    view = direct.team_choices(case.h.root)
    assert view["chains"]["chain-opencode"] == [
        ["check-model@high"],
        ["claude-model@high"],
        ["build-model@high"],
    ]
    assert "team/example/audit" not in view["teams"]["example"]["bindings"]
    case.terms["tasks"].update(other["tasks"])
    quality = dict.fromkeys(case.terms["tasks"], {})
    with pytest.raises(ValueError):
        case.publish(quality=quality, required_audits=["SYN-2"])
    case.publish(quality=quality, required_audits=["SYN-3"])
    assert "AUD" not in case.inspect()["bindings"]
    assert (
        team.inspect(case.h.root, "SYN-1", "SYN-3", case.watch)["bindings"]["AUD"]
        == "team/north/assess"
    )


def test_missing_roster_and_malformed_chain_have_no_cached_answer(tmp_path):
    root = projects.configure(tmp_path / "selected", "EXAMPLE")
    (root / "orchestration/tooling.yml").write_text(routes.TOOLING)
    file = projects._fleet(root)
    file.write_text(routes.POLICY)
    assert direct.team_choices(root)["teams"]
    policy = yaml.safe_load(routes.POLICY)
    policy["bindings"] = {}
    file.write_text(yaml.safe_dump(policy))
    assert not direct.team_choices(root)["teams"]
    file.write_text(
        routes.POLICY.replace(
            "check: [[check-model@high], [build-model@high]]", "check: [[missing]]"
        )
    )
    with pytest.raises(ValueError):
        direct.team_choices(root)
    file.unlink()
    with pytest.raises(OSError):
        direct.team_choices(root)


def test_different_selected_policy_cannot_supply_a_missing_team(delivery):
    case = delivery
    old_policy = (case.h.config / "fleet.yml").read_bytes()
    other = add_team(case, audit=True)
    elsewhere = case.h.root / "unselected"
    elsewhere.mkdir()
    (elsewhere / "fleet.yml").write_bytes((case.h.config / "fleet.yml").read_bytes())
    (case.h.config / "fleet.yml").write_bytes(old_policy)
    case.terms = other
    with pytest.raises(ValueError):
        case.publish()
    assert not case.h.world.agents and not case.suite.goal.exists()


def test_extension_cannot_clear_a_pinned_route_filter(delivery):
    case = delivery
    allowed = [
        dict(
            provider="example",
            account="review",
            model="one",
            effort="high",
            mode="default",
        )
    ]
    key = case.publish(routes={"QA": allowed})
    more = add_team(case)
    with patch.dict(os.environ):
        os.environ.pop("PASEO_AGENT_ID")
        with pytest.raises(ValueError, match="task_fixed"):
            team.extend(
                case.watch,
                key,
                more,
                authorization="a" * 64,
                routes={"QA": []},
                quality={"SYN-3": {}},
            )
        team.extend(
            case.watch, key, more, authorization="a" * 64, quality={"SYN-3": {}}
        )
    assert (
        lifecycle.reviewers(lifecycle.extension(key), "SYN-3")["QA"]["routes"]
        == allowed
    )


def test_inspection_rechecks_the_current_activation(delivery):
    case = delivery
    case.publish()
    settings = case.h.config / "tooling.yml"
    settings.write_text(
        settings.read_text().replace(
            "recovery_scope: fleet", "recovery_scope: fleet\n  activation_realm: demo"
        )
    )
    with pytest.raises(ValueError, match="activat"):
        case.inspect()


def test_permission_change_transfers_once_after_the_writer_settles():
    import test_fleet_lead_goal as lead

    case = lead.LeadGoal()
    case.setUp()
    try:
        add_team(case, audit=True)
        file = case.h.config / "fleet.yml"
        data = yaml.safe_load(file.read_text())
        del data["bindings"][review.AUD]
        file.write_text(yaml.safe_dump(data))
        case.begin(merge=True)
        key = case.plan()["delivery_id"]
        old = case.saved(key)
        case.case.start()
        before = case.h.state(case.case.root)
        assignment = before["attempts"][-1]["assignment_id"]
        target = dict(case.order["tasks"]["SYN-2"], binding="team/north/implement")
        request = dict(
            assignment=assignment,
            writer_receipt=str(case.h.root / (case.case.root + ".evidence.json")),
            reason="The fix changes permissions.",
        )
        order = dict(
            case.order,
            tasks={"SYN-2": target},
            required_audits=["SYN-2"],
            audit_transfers={"SYN-2": request},
        )
        assert case.plan(order)["reason"] == "writer_unsettled"
        assert case.saved(key) == old
        case.suite.settle(case.case.root, 0)
        for stale in (dict(request, assignment="d" * 64), dict(request, reason="")):
            assert case.plan(dict(order, audit_transfers={"SYN-2": stale})).get(
                "reason"
            )
        assert case.saved(key) == old
        case.watch.registration.side_effect = lambda pin, key: (
            None if key == fixture.BUILDER else case.h.world.grant
        )
        assert case.plan(order).get("reason") == "missing_authority"
        case.watch.registration.side_effect = None
        case.h.world.agents[case.case.worker]["status"] = "running"
        case.h.world.write()
        assert case.plan(order).get("reason") == "writer_unsettled"
        case.h.world.close_worker(case.case.worker)
        assert case.saved(key) == old
        answer = case.plan(order)
        assert answer.get("delivery_id") == key, answer
        record = case.saved(key)
        assert case.plan(order)["delivery_id"] == key
        assert record == case.saved(key)
        assert record["versions"] == [
            [guidance._hash(old["terms"]), guidance._hash(old["lifecycle"])]
        ]
        assert case.case.charges() == 1 and case.h.state(case.case.root) == before
        assert record["terms"]["tasks"]["SYN-2"] == target
        assert record["lifecycle"]["required_audits"] == ["SYN-2"]
        assert record["lifecycle"]["transfers"]["SYN-2"]["binding"] == fixture.BUILDER
        assert (
            lifecycle.previous_team(record, before["delivery"])["binding"]
            == fixture.BUILDER
        )
        with (
            guidance._history(record["terms"]["project"]) as db,
            pytest.raises(ValueError, match="task_fixed"),
        ):
            lead.delivery.reserve(
                db, record["terms"]["project"], case.case.root, before, "resuming"
            )
        assert case.suite.propose("QA")["binding"] == "team/north/check"
        qa = str(case.checked("QA"))
        audit = str(case.checked("AUD"))
        assert case.case.charges() == 3
        check = lead.lead_goal.release_check
        assert (
            check(case.watch, "SYN-2", case.suite.commit, [qa, audit])["status"]
            == "verified"
        )
        assert case.plan(case.order)["reason"] == "task_fixed"
        assert record == case.saved(key)
    finally:
        case.doCleanups()


def test_unavailable_role_blocks_only_the_task_that_needs_it(delivery):
    case = delivery
    other = add_team(case, audit=True)
    key = case.publish(quality={"SYN-2": {}})

    def registration(pin, binding):
        if binding in (fixture.BUILDER, "team/north/assess"):
            return None
        return case.h.world.grant

    case.watch.registration.side_effect = registration
    with patch.dict(os.environ):
        os.environ.pop("PASEO_AGENT_ID")
        quality = {"SYN-2": {}, "SYN-3": {}}
        with pytest.raises(ValueError, match="missing_authority"):
            team.extend(
                case.watch,
                key,
                other,
                authorization="a" * 64,
                quality=quality,
                required_audits=["SYN-3"],
            )
        team.extend(case.watch, key, other, authorization="a" * 64, quality=quality)
    with pytest.raises(ValueError, match="missing_authority"):
        case.inspect()
    assert team.inspect(case.h.root, "SYN-1", "SYN-3", case.watch)["bindings"] == {
        "SWE": "team/north/implement",
        "QA": "team/north/check",
    }

"""A route inspection can never create an order, even for readers."""

import json
import sys
from types import ModuleType

import pytest

from test_fleet_direct import KEY, Catalog
from kontor_fleet import __main__ as cli, direct, dispatch, guidance
from kontor_fleet.project import Project

AUDIT = KEY.replace("/implement", "/audit")


def snapshot(folder):
    """Detect new directories, state files and rewrites of identical content."""
    return {p.relative_to(folder): (p.stat().st_mode, p.stat().st_mtime_ns,
                                     p.read_bytes() if p.is_file() else None)
            for p in folder.rglob("*")}


@pytest.fixture()
def inspection(tmp_path, monkeypatch, capsys):
    sandbox = tmp_path.resolve()
    config = sandbox / "config"
    config.mkdir()
    fake = Catalog(config)
    fake.policy.write_bytes(fake.policy.read_bytes().replace(KEY.encode(), AUDIT.encode()))
    fake.selector.write_text(fake.selector.read_text().replace(
        "key: EXAMPLE,", "key: EXAMPLE, resource_roots: {root: fixture},"))
    (config / "orchestration/tooling.yml").write_text(
        "direct_delivery:\n  recovery_scope: fleet\n  slot_roles: {audit: AUD}\n"
    )
    assignment = sandbox / "assignment.json"
    assignment.write_text(json.dumps(dict(goal_id="audit-1", role="AUD", operation="audit",
                                         risk="consequential", brief="Private review request")))
    monkeypatch.setenv("XDG_STATE_HOME", str(sandbox / "state"))
    monkeypatch.setenv("HOME", str(sandbox))
    monkeypatch.delenv("KONTOR_CONFIG_DIR", raising=False)
    monkeypatch.setattr(direct.subprocess, "run", fake)

    def forbidden(*args, **kwargs):
        pytest.fail("inspection reached an execution or refresh API")

    for module, names in (
        (guidance, ["prepare", "_history", "record"]),
        (dispatch, ["direct_guidance", "dispatch"]),
    ):
        for name in names:
            monkeypatch.setattr(module, name, forbidden)

    def check(*extra, status=0, binding=AUDIT, with_assignment=True):
        argv = ["kontor-fleet", "--config-dir", str(config), "resolve",
                "--binding-key", binding, "--preflight"]
        if with_assignment:
            argv.extend(["--assignment", str(assignment)])
        monkeypatch.setattr(sys, "argv", [*argv, *extra])
        before = snapshot(sandbox)
        monkeypatch.setattr(Project, "current", forbidden)
        rc = cli.main()
        assert before == snapshot(sandbox)
        output = capsys.readouterr()
        assert rc == status, output
        for marker in ("private-marker", "Private review request", '"prompt"', '"guidance"'):
            assert marker not in output.out + output.err
        answer = json.loads(output.out)
        assert answer["proposal_only"] and answer["native_actuation_authorized"] is False
        assert answer["status"] == ("ready" if status == 0 else "held")
        return answer

    return fake, assignment, check


def test_audit_proposal_leaves_no_state(inspection):
    fake, _, check = inspection
    for assigned in [True, False]:
        result = check(with_assignment=assigned)
        assert result["route"]["provider"] == "codex"
        assert result["role"] == "AUD"
        assert result["route"]["binding_key"] == AUDIT
    assert not (fake.folder.parent / "state").exists()


def test_route_only_project_needs_no_delivery_or_ledger(inspection):
    fake, _, check = inspection
    (fake.folder / "orchestration/tooling.yml").unlink()
    answer = check(with_assignment=False)
    assert answer["route"]["provider"] == "codex"
    assert answer["role"] is None
    assert check(status=1)["condition"] == "matching_role"


def test_reader_label_cannot_mask_writer_brief(inspection):
    fake, assignment, check = inspection
    order = json.loads(assignment.read_text())
    assignment.write_text(json.dumps(dict(order, brief="SWE • EXAMPLE-1 • Fix")))
    assert check(status=1)["condition"] == "matching_role"
    assert not fake.queries


def test_registered_project_keeps_the_recorded_selector_and_existing_ledger(inspection):
    fake, _, check = inspection
    (fake.folder.parent / "state").mkdir()
    machine = Project(fake.folder)
    saved = machine.bind()
    ledger = guidance._state_file(machine.identity)
    ledger.write_bytes(b"sealed historical data")
    fake.policy.write_bytes(fake.policy.read_bytes() + b"\n# unpublished change\n")
    fake.folder = saved
    fake.policy = saved / "orchestration/fleet.yml"
    assert check()["route"]["account"] == "codex-primary"
    assert machine.selected() == saved


def test_exhausted_provider_can_propose_an_alternative_without_switching(inspection):
    fake, _, check = inspection
    fake.rung = {"provider": "opencode-deep", "model": "deep/green", "effort": "max"}
    route = check("--unavailable-account", "codex-primary", "--excluded-vendor", "red")["route"]
    assert route["account"] == "opencode-deep"
    assert route["unavailable_accounts"] == ["codex-primary", "codex-secondary"]
    assert route["excluded_vendors"] == ["red"]
    assert route["native_actuation_authorized"] is False


def test_writer_is_equally_read_only(inspection):
    fake, assignment, check = inspection
    fake.policy.write_bytes(fake.policy.read_bytes().replace(AUDIT.encode(), KEY.encode()))
    (fake.folder / "orchestration/tooling.yml").write_text(
        "direct_delivery:\n  recovery_scope: fleet\n  slot_roles: {implement: SWE}\n"
    )
    assert check(binding=KEY, status=1)["condition"] == "matching_role"
    assignment.write_text(json.dumps(dict(goal_id="write-1", role="SWE", operation="implement",
                                          risk="consequential", brief="SWE • EXAMPLE-1 • Fix")))
    assert check(binding=KEY)["role"] == "SWE"


def test_unavailable_or_excluded_routes_and_wrong_role_hold(inspection):
    fake, _, check = inspection
    fake.providers.clear()
    assert check(status=1)["condition"] == "eligible_route"
    assert check(status=1, binding="advisor/difficult")["condition"] == "matching_role"


def test_assignment_and_optional_inspection_paths_are_separate(inspection, monkeypatch):
    fake, assignment, check = inspection
    folder = fake.folder.parent
    placement = folder / "placement.json"
    placement.write_text("{}")
    pair = folder / "pair.json"
    pair.write_text(json.dumps(dict(task_catalog=str(folder), installed_catalog=str(fake.folder),
                                    installed_revision="a" * 40)))
    delivery = ModuleType("kontor_fleet.delivery")
    reconciliation = ModuleType("kontor_fleet.reconciliation")

    inspected = []

    def placement_check(*args, route=None):
        inspected.append(route)
        assert args == (fake.folder, AUDIT, assignment, placement)
        return {"status": "held", "reason": "expired"}

    def workflow_check(*args):
        assert args == (folder, fake.folder, "a" * 40)
        return {"status": "ready"}

    delivery.preflight = placement_check
    reconciliation.workflow = workflow_check
    for module in (delivery, reconciliation):
        monkeypatch.setitem(sys.modules, module.__name__, module)
    for missing_provider in [False, True]:
        inspected.clear()
        if missing_provider:
            fake.providers.clear()
        answer = check("--placement", str(placement), "--workflow-pair", str(pair), status=1)
        assert inspected == ([None] if missing_provider else [None, answer["route"]])
        assert answer["placement"]["reason"] == "expired"
        assert answer["workflow"]["status"] == "ready"
    pair.write_text("{}")
    assert check("--workflow-pair", str(pair), status=1)["workflow"]["status"] == "held"


@pytest.mark.parametrize("args", [
    ["--preflight", "--issue-guidance"],
    ["--placement", "placement.json"],
    ["--preflight", "--placement", "placement.json"],
    ["--workflow-pair", "pair.json"],
])
def test_contradictory_options_rejected_before_resolution(inspection, args, monkeypatch):
    fake, _, _ = inspection
    monkeypatch.setattr(sys, "argv", ["kontor-fleet", "--config-dir", str(fake.folder),
                                      "resolve", "--binding-key", AUDIT, *args])
    before = snapshot(fake.folder.parent)
    with pytest.raises(SystemExit) as error:
        cli.main()
    assert error.value.code == 2 and not fake.queries
    assert snapshot(fake.folder.parent) == before

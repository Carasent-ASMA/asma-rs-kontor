"""A prior Fleet reservation can supply only its authenticated primary input."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import test_fleet_components as support
from kontor_fleet import delivery, integration, successor


class LegacyComponent(unittest.TestCase):
    def test_historical_module_supplies_its_own_companion(self):
        fixture = support.Components()
        self.addCleanup(fixture.doCleanups)
        fixture.setUp()
        with patch.object(delivery, "now", support.WALL_CLOCK), \
                patch.object(integration, "adapter", fixture.adapter), \
                patch.object(integration, "project_config", return_value=fixture.h.root):
            _exercise(fixture)


def _exercise(fixture):
    h, case = fixture.h, fixture.c
    bind = delivery.bind

    def pre_upgrade(project, fields, place, binding, watch, state, **options):
        # Exercise the original reservation shape before the first save.
        # Never edit an existing order, settlement, evidence or pin.
        terms = bind(project, fields, place, binding, watch, state, **options)
        if not state["revision"] and terms is not None:
            state["delivery"].pop("checkout", None)
        return terms

    with patch.object(delivery, "bind", pre_upgrade):
        started = fixture.enroll()
    case.suite.settle(started, 1)
    state = h.state(started)
    assert "checkout" not in state["delivery"]
    plan = case.plan(fixture.order)
    assert plan["status"] == "active", plan
    identity = plan["delivery_id"]
    record = delivery._read(identity, envelope=True)
    with delivery._snapshot(h.project) as db:
        part = integration.current(record, support.TASK, "cli")
        proof = integration.inputs(db, identity, record, support.TASK, part)["module"]
        assert proof["revision"] == case.suite.commit
        assert proof["writer"] == state["attempts"][-1]["assignment_id"]

        def check(candidate, *, dep="module", **changed):
            successor.validate_input(db, identity, candidate, support.TASK, dep, **dict(proof, **changed))

        fixture.assertRaises(ValueError, check, record, revision=fixture.plan["module"]["baseline"])
        fixture.assertRaises(ValueError, check, record, evidence="0" * 64)
        fixture.assertRaises(ValueError, check, record, dep="cli")
        fixture.assertRaises(ValueError, check, dict(record, versions=[]))
        for key in ("owner", "project_id"):
            altered = deepcopy(record)
            altered["terms"][key] = "other"
            fixture.assertRaises(ValueError, check, altered)
        for key in ("workspace_id", "baseline"):
            altered = deepcopy(record)
            integration.plan(altered, support.TASK)["parts"]["module"][key] = "other"
            fixture.assertRaises(ValueError, check, altered)

    files = fixture.files("historical-companion", "cli")
    assert h.deliver(*files)["status"] == "accepted"
    fixture.render(proof["revision"])
    fixture.settle("historical-companion", fixture.cli)
    assert case.case.charges() == 4  # Original module, companion, QA and audit.
    assert h.state(started) == state

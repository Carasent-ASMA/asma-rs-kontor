"""A missed review event excludes one capture path, including at the send recheck."""

import json
from unittest.mock import patch

import pytest

import test_fleet_direct as native
import test_fleet_lifecycle as fixture
from test_fleet_intermediate_tools import success
from kontor_fleet import direct, review_witness


def test_healthy_model_on_same_review_account():
    case = fixture.LifecycleTests()
    case.setUp()
    try:
        h = case.h
        policy = h.config / "fleet.yml"
        other = "model-other"
        policy.write_text(policy.read_text().replace(
            "chains:", f"  second: {{domain: blue_domain, id: {other}, vendor: claude, efforts: [high]}}\nchains:"
        ).replace("check: [[check-model@high],", "check: [[claude-model@high], [second@high],"))
        h.host.write_text(h.host.read_text().replace(
            "serves: {claude-model:", "serves: {second: " + other + ", claude-model:"))
        paseo = h.world.paseo
        available = False

        def catalog(args):
            result = paseo(args)
            if available and args == ["provider", "models", "claude"]:
                result.stdout = json.dumps(json.loads(result.stdout) + [dict(id=other, thinkingOptionIds=["high"])])
            return result

        case.enterContext(patch.object(h.world, "paseo", catalog))
        case.adopt()
        case.case.start()
        case.settle(case.case.root, 0)
        first = case.propose()
        job, place = case.files(first)
        goal = first["assignment"]["goal_id"]

        def send(**options):
            result = h.deliver(job, place, binding=fixture.AUD, excluded=("red",), **options)
            assert result["status"] != "history_unconfirmed", result.get("note")
            return result["status"]

        # The fixture listener starts but never persists its terminal event.
        with patch.object(review_witness, "configured", return_value=True), patch.object(review_witness, "start") as start:
            assert send() == "accepted"
            start.assert_called_once()
        h.world.process_requests()
        original = h.state(goal)["attempts"][-1]
        reviewer = original["agent_id"]
        agent = h.world.agents[reviewer]
        h.world.add_entry(agent, success(), agent["current_turn"])
        h.finish(reviewer, "Review\nHOLD")
        assert send() == "review_unconfirmed"
        assert "review_witness" not in h.state(goal)
        h.record(goal, outcome="inconclusive", executor=reviewer, verifier=fixture.leases.LEAD,
                 evidence=dict(revision=case.commit, role="AUD", answer="Review\nHOLD", verdict="unconfirmed"))
        h.world.close_worker(reviewer)
        h.world.write()

        successor = case.propose()
        job, place = case.files(successor)
        before = len(h.world.requests())
        with pytest.raises(direct.DirectRouteError):
            send()
        available = True
        with pytest.raises(direct.DirectRouteError):
            send(unavailable=(original["account"],))
        assert len(h.world.requests()) == before
        assert case.case.charges() == 2
        assert send() == "accepted"
        h.world.process_requests()
        current = h.state(successor["assignment"]["goal_id"])["attempts"][-1]
        assert original["model"] != current["model"] == other
        assert original["provider"] == current["provider"] == "claude"
        assert original["account"] == current["account"] == "acct-blue"
        assert current["agent_id"] != reviewer
        assert case.case.charges() == 3
        count = len(h.world.requests())
        assert send() == "accepted"
        assert len(h.world.requests()) == count
        assert case.case.charges() == 3
    finally:
        case.doCleanups()


def test_capture_exclusion_requires_provider_model_and_account(tmp_path, monkeypatch):
    catalog = native.Catalog(tmp_path)
    monkeypatch.setattr(direct.subprocess, "run", catalog)
    catalog.models["codex"][0]["thinkingOptionIds"] = ["xhigh"]
    catalog.host.write_text(catalog.host.read_text().replace("efforts: [xhigh]", "efforts: [low, xhigh]"))
    route = ("codex", "next", "codex-primary")

    def select(*blocked):
        return direct.resolve_direct(catalog.folder, catalog.host, native.KEY, excluded_routes=frozenset(blocked))

    result = select(("other", *route[1:]), ("codex", "fast", route[2]), (*route[:2], "codex-secondary"))
    assert tuple(result[k] for k in ("provider", "model", "account")) == route
    # The policy double tries the excluded route despite the filtered observations.
    with pytest.raises(direct.DirectRouteError, match="no matching native evidence"):
        select(route)
    observations = json.loads(catalog.options["--route-health"])["observations"]
    assert [(r["model"], r["effort"]) for r in observations if r["account"] == route[2]] == [("fast", "xhigh")]

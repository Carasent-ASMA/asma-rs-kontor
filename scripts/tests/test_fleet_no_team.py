"""A private approved project goes offline. Do not bind another project while waiting."""

from pathlib import Path
from tempfile import gettempdir
import test_fleet_lead_goal as goals
from kontor_fleet import lead_goal


def test_non_dispatch_progress_survives_an_offline_project():
    g = goals.LeadGoal()
    try:
        g.setUp()
        g.begin()
        before = g.goal()
        source = (g.h.config / "fleet.yml").resolve(strict=True)
        assert source.is_relative_to(Path(gettempdir()).resolve(strict=True))
        original = source.read_bytes()

        def check(phase):
            message = "Checked the current scope during " + phase
            outcome = lead_goal.submit("say", dict(kind="checking", text=message))
            assert outcome["status"] == "checking" and g.goal()["now"] == message
            assert all(
                g.goal()[k] == before[k]
                for k in ["id", "mark", "result", "limit", "merge", "release"]
            )
            result = g.plan()
            assert result.get("status") == "held"
            assert not g.h.world.agents

        g.watch._selected.side_effect = FileNotFoundError("no selected project")
        check("no source")
        g.watch._selected.side_effect = None
        missing = source.with_name("unavailable-roster")
        assert not missing.exists()
        source.rename(missing)
        try:
            check("missing team policy")
        finally:
            missing.rename(source)
        assert source.read_bytes() == original
        assert g.plan()["status"] == "active"
        g.case.start()
        assert g.case.charges() == 1
        assert len(g.h.world.agents) == 1
        assert g.goal()["id"] == before["id"]
    finally:
        g.doCleanups()

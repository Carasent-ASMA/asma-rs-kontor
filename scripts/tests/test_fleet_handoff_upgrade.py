"""A prepared review must survive a change of briefing format before reservation."""

import json
import sqlite3
from pathlib import Path
from unittest.mock import patch

import pytest

import test_fleet_handoff_progress as progress
from kontor_fleet import delivery, guidance, handoff, lifecycle


def test_unreserved_review_recovers_with_the_same_inputs_and_owner():
    case = progress.HandoffProgress("test_accepted_correction_returns_to_independent_qa")
    case.setUp()
    try:
        case.manual_correction()
        key = case.h.state(case.s.writer)["attempts"][-1]["assignment_id"]
        grant = case.w.grant

        def prepare():
            return handoff._derive(case.h.project, key, lambda: grant, lambda *_: grant)

        # The earlier release used notice() before review reports were included.
        with patch.object(lifecycle, "review_context", lambda db, review, bundle: (lifecycle.notice(db, review), {})):
            prior = prepare()
        original = Path(prior["assignment"])
        place = Path(prior["placement"])
        before = original.read_bytes()
        placement = place.read_bytes()
        assert b"Prior report:" not in before
        assert case.case.charges() == 3
        for path, data in ((original, before), (place, placement)):
            path.write_bytes(data + b" ")
            with pytest.raises(delivery.Hold, match="checkpoint_mismatch"):
                prepare()
            assert path.read_bytes() == data + b" "
            path.write_bytes(data)
        assert case.case.charges() == 3
        with patch.object(handoff.supervision, "parent_identity", return_value="e"*64):
            with pytest.raises(delivery.Hold, match="watch_changed"):
                prepare()
        # A stray earlier watch is evidence even without a complete order.
        with guidance._history(case.h.project) as db:
            db.execute("INSERT INTO supervised VALUES (?,?)", (prior["goal_id"], "{}"))
        with pytest.raises(delivery.Hold, match="existing_order"):
            prepare()
        with guidance._history(case.h.project) as db:
            db.execute("DELETE FROM supervised WHERE goal=?", (prior["goal_id"],))
        refreshed = prepare()
        assert refreshed == prepare()
        current = Path(refreshed["assignment"])
        assert current != original and refreshed["placement"] == str(place)
        assert all(prior[name] == refreshed[name] for name in ("goal_id", "parent", "parent_proof", "grant", "binding"))
        assert b"Prior report:" in current.read_bytes()
        original.write_bytes(before + b" ")
        with pytest.raises(delivery.Hold, match="checkpoint_mismatch"):
            handoff._files(refreshed)
        original.write_bytes(before)
        assert handoff._files(refreshed) == refreshed["handoff"]["files"]
        assert json.loads(before)["goal_id"] == json.loads(current.read_bytes())["goal_id"]
        assert case.case.charges() == 3
        case.expect_recheck()
        state = case.h.state(refreshed["goal_id"])
        assert state["delivery"]["review_findings"]
        assert state["watch_intent"] == guidance._hash(refreshed)
        assert original.read_bytes() == before and place.read_bytes() == placement
        assert case.case.charges() == 4
    finally:
        case.doCleanups()


def test_earlier_effect_prevents_brief_replacement():
    db = sqlite3.connect(":memory:")
    try:
        for table in ("dispatch", "supervised", "slots", "delivery_spend", "pins", "delivery_refusals"):
            key = "goal_id" if table == "pins" else "goal"
            db.execute(f"CREATE TABLE {table} ({key} TEXT)")
            db.execute(f"INSERT INTO {table} VALUES (?)", (table,))
        handoff._unreserved(db, "new")
        for table in ("dispatch", "supervised", "slots", "delivery_spend", "pins", "delivery_refusals"):
            with pytest.raises(delivery.Hold, match="existing_order"):
                handoff._unreserved(db, table)
    finally:
        db.close()

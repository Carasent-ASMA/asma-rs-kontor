"""Direct outcomes at an authority boundary and an unavailable worker."""

import unittest
from unittest.mock import patch
from kontor_fleet import delivery, dispatch


class HandoffDecisions(unittest.TestCase):
    def test_order_ceiling(self):
        cutoff = "2027-01-01T10:00:00Z"
        state = {"delivery": {"id": "a" * 64, "ceiling": cutoff}}
        with (
            patch.object(delivery, "_read", return_value={}),
            patch.object(delivery, "now", return_value=delivery._utc(cutoff)),
        ):
            with self.assertRaises(delivery.Hold) as caught:
                delivery.check(state)
        self.assertEqual(caught.exception.fact["reason"], "hard_deadline")
        self.assertEqual(caught.exception.fact["status"], "terminal")

    def test_select_eligible_replacement(self):
        original = "ea89dc8d-692a-4f13-aa44-a514079b8020"
        idle = "44abaae0-6a54-40a4-a162-4647f71a37fc"
        place = {"workspace_id": "work", "task": "TASK-005"}
        validated = {"agent_id": original, "prior_owner": None, "role": "SWE"}
        seats = [
            dict(
                id=original,
                workspaceId="work",
                status="closed",
                waitingOn=0,
                providerUnavailable=True,
            )
        ]
        with patch.object(dispatch, "_rows", return_value=seats):
            self.assertEqual(dispatch._select_builder(place, validated), "new")
            seats.append(
                dict(
                    id=idle,
                    workspaceId="work",
                    status="idle",
                    waitingOn=0,
                    labels={"role": "SWE", "task": "TASK-005"},
                )
            )
            self.assertEqual(dispatch._select_builder(place, validated), idle)

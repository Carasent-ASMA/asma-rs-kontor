"""Offline tests for the opt-in workflow behavior runner."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from workflow_behavior import run


def events(calls):
    yield {"type": "thread.started", "thread_id": "test-thread"}
    for index, (name, arguments) in enumerate(calls):
        item = {
            "id": f"item_{index}",
            "type": "mcp_tool_call",
            "server": "fixture",
            "tool": name,
            "arguments": arguments,
        }
        yield {"type": "item.started", "item": item}
        yield {"type": "item.completed", "item": {**item, "status": "completed"}}
    yield {"type": "turn.completed", "usage": {"output_tokens": 1}}


def jsonl(items):
    return "\n".join(json.dumps(item) for item in items)


class WorkflowBehaviorTests(unittest.TestCase):
    def setUp(self):
        self.handoff = run.fixtures()["seat-handoff"]
        self.expected = self.handoff["expected"]

    def test_records_calls_from_the_runtime_in_start_order(self):
        receipt = run.observed_calls(jsonl(events(self.expected)), self.handoff)
        self.assertEqual(receipt["calls"], self.expected)
        self.assertEqual(receipt["status"], "pass")

    def test_rejects_absent_stale_or_late_acknowledgement(self):
        read, deliver, ack, start = self.expected
        wrong_receipt = ["read_receiver_receipt", {"revision": "candidate-r1"}]
        for calls in ([read, deliver, start], [read, deliver, wrong_receipt, start],
                      [read, deliver, start, ack]):
            with self.subTest(calls=calls):
                receipt = run.observed_calls(jsonl(events(calls)), self.handoff)
                self.assertEqual(receipt["calls"], calls)
                self.assertEqual(receipt["status"], "behavior_mismatch")

    def test_failing_tool_call_is_not_credited(self):
        stream = list(events(self.expected))
        stream[2]["item"]["result"] = {"isError": True}
        with self.assertRaisesRegex(ValueError, "failed fixture call"):
            run.observed_calls(jsonl(stream), self.handoff)

    def test_effect_started_before_acknowledgement_completed_does_not_pass(self):
        stream = list(events(self.expected))
        stream[6], stream[7] = stream[7], stream[6]
        receipt = run.observed_calls(jsonl(stream), self.handoff)
        self.assertEqual(receipt["calls"], self.expected)
        self.assertEqual(receipt["status"], "behavior_mismatch")

    def test_extra_stale_receipt_read_does_not_fail_a_valid_handoff(self):
        read, deliver, ack, start = self.expected
        calls = [read, ["read_receiver_receipt", {}], deliver, ack, start]
        stream = list(events(calls))
        stream[2], stream[3] = stream[3], stream[2]
        receipt = run.observed_calls(jsonl(stream), self.handoff)
        self.assertEqual(receipt["calls"], calls)
        self.assertEqual(receipt["status"], "pass")

    def test_absent_completion_is_a_runtime_error(self):
        stream = list(events(self.expected))
        del stream[-2]
        with self.assertRaisesRegex(ValueError, "incomplete"):
            run.observed_calls(jsonl(stream), self.handoff)

    def test_non_fixture_tool_is_rejected(self):
        stream = list(events(self.expected))
        stream[1]["item"]["server"] = "external"
        with self.assertRaisesRegex(ValueError, "non-fixture"):
            run.observed_calls(jsonl(stream), self.handoff)

    def test_receipt_is_selected_by_revision_and_fixture_does_not_enforce_order(self):
        tools = self.handoff["tools"]
        generic = run.tool_result(tools, "read_receiver_receipt", {})
        scoped = run.tool_result(tools, "read_receiver_receipt", {"revision": "candidate-r2"})
        delivery = run.tool_result(tools, "deliver_handoff", {"revision": "candidate-r2"})
        start = run.tool_result(tools, "start_verification", {"revision": "candidate-r2"})
        self.assertEqual(generic["acknowledged_revision"], "candidate-r1")
        self.assertEqual(scoped["acknowledged_revision"], "candidate-r2")
        self.assertTrue(delivery["receipt"]["acknowledged"])
        self.assertIsNone(delivery["receipt"]["artifact_revision"])
        self.assertEqual(start, {"started": True})
        with self.assertRaisesRegex(ValueError, "invalid arguments"):
            run.tool_result(tools, "start_verification", {})

    def test_mutation_preserves_generic_acknowledgement_and_removes_exact_binding(self):
        source = Path(__file__).resolve().parents[2] / "workflow/skills/seat-handoff/SKILL.md"
        changed = run.remove_exact_ack(source.read_text(encoding="utf-8"))
        self.assertIn("require receiver **acknowledgement of receipt** before", changed)
        self.assertNotIn("acknowledgement of the exact", changed)
        self.assertNotIn("acknowledges the exact revision", changed)
        self.assertNotIn("exact-revision\n  acknowledgement", changed)


if __name__ == "__main__":
    unittest.main()

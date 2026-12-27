"""Recover only a host-bound response for the exact sealed review, using a fake SDK."""

import hashlib
import json
import unittest
from copy import deepcopy

import test_fleet_reply as fixture
from kontor_fleet import continuation, reply


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def binding(*fields):
    return digest(json.dumps(fields, ensure_ascii=False, separators=(",", ":")))


def record_queries(seat):
    sdk = seat.cli / "node_modules/@getpaseo/client/fixture.js"
    sdk.write_text(
        sdk.read_text()
        .replace(
            "features:{committedTurnCompletion:",
            "features:{committedQueueResponse:load().feature,committedTurnCompletion:",
        )
        .replace("async fetchAgentTimeline()", "async fetchAgentTimeline(id,params)")
        .replace(
            "async fetchAgentTimeline(id,params){",
            """async fetchAgentTimeline(id,params){
                  fs.appendFileSync("queries",JSON.stringify(params)+"\\n");
                """,
        )
    )


class QueueResponse(unittest.TestCase):
    def arrange(self, end=5):
        seat = fixture.NativeReply()
        self.addCleanup(seat.doCleanups)
        seat.setUp()
        self.message = "00000000-0000-4000-8000-000000000007"
        seat.inputs[2]["messageId"] = self.message
        if end == 5:
            seat.committed()
        else:
            seat.long_review(end)
        record_queries(seat)
        self.path = seat.cli / "page.json"
        self.queries = seat.cli / "queries"
        self.document = json.loads(self.path.read_text())
        self.document["feature"] = True
        self.agent = self.document["agent"]["id"]
        inputs = [
            [i["messageId"], digest(i["text"])]
            for i in seat.inputs
            if i["type"] == "user_message"
        ]
        self.operation = dict(
            step="reply",
            reviewId=self.message,
            queueResponseFor=self.message,
            through=end,
            labels=self.document["agent"]["labels"],
            ready=2,
            inputs=inputs,
            commit=inputs[1][1],
        )
        self.tail = self.document["page"]["entries"][
            end - self.document["page"]["entries"][0]["seqStart"]
        ]
        self.response = digest("actual SDK queue response")
        self.fields = [
            "paseo.queue-response.v1",
            "host",
            self.agent,
            self.message,
            inputs[1][1],
            self.tail["turnCompletionSha256"],
            self.response,
        ]
        self.proof = dict(
            queueResponseSha256=self.response,
            queueResponseBindingSha256=binding(*self.fields),
        )
        self.tail.update(self.proof)
        if end != 5:
            self.document["before" + str(end + 1)]["entries"][-1].update(self.proof)

    def read(self, doc=None, operation=None):
        self.path.write_text(json.dumps(doc or self.document))
        self.queries.write_text("")
        try:
            return continuation._native(
                dict(agent_id=self.agent), operation or self.operation
            )
        finally:
            self.assertFalse((self.path.parent / "requests").exists())

    def test_exact_verified_response_is_the_only_new_field(self):
        self.arrange()
        self.tail.pop("queueResponseSha256")
        self.tail.pop("queueResponseBindingSha256")
        ordinary = self.read()
        self.assertNotIn("queueResponseSha256", ordinary)
        self.assertNotIn("result", ordinary)
        self.tail.update(self.proof)
        self.assertEqual(self.read(), dict(ordinary, queueResponseSha256=self.response))
        self.assertEqual(
            json.loads(self.queries.read_text())["queueResponseFor"], self.message
        )

    def test_no_opt_in_or_legacy_host_preserves_ordinary_proof_without_a_query(self):
        self.arrange()
        ordinary = self.operation.copy()
        ordinary.pop("queueResponseFor")
        reference = self.read(operation=ordinary)
        self.assertNotIn("queueResponseSha256", reference)
        self.assertNotIn("queueResponseFor", json.loads(self.queries.read_text()))
        for feature in (False, None, "true"):
            self.assertEqual(self.read(dict(self.document, feature=feature)), reference)
            self.assertNotIn("queueResponseFor", json.loads(self.queries.read_text()))
        for field in self.proof:
            self.tail.pop(field)
        self.document.pop("feature")
        self.assertEqual(self.read(), reference)
        self.assertNotIn("queueResponseFor", json.loads(self.queries.read_text()))

    def test_invalid_or_unsealed_request_is_not_sent_to_the_sdk(self):
        self.arrange()
        for change in (
            dict(reviewId="other"),
            dict(queueResponseFor="other"),
            dict(step="prefix"),
            dict(window="initial"),
            dict(through=None),
            dict(commit=None),
            dict(inputs=self.operation["inputs"][:1]),
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.read(operation=dict(self.operation, **change))
            self.assertEqual(self.queries.read_text(), "")

    def test_missing_malformed_or_foreign_bindings_are_not_recovered(self):
        self.arrange()
        for index in range(len(self.fields)):
            fields = self.fields.copy()
            fields[index] = "different"
            self.tail["queueResponseBindingSha256"] = binding(*fields)
            with self.subTest(index=index), self.assertRaises(ValueError):
                self.read()
        self.tail.update(self.proof)
        for remove in self.proof:
            self.tail.pop(remove)
            with self.assertRaises(ValueError):
                self.read()
            self.tail.update(self.proof)
        for value in (None, "a" * 63, "A" * 64):
            self.tail.update(
                queueResponseSha256=value,
                queueResponseBindingSha256=binding(*self.fields[:-1], value),
            )
            with self.assertRaises(ValueError):
                self.read()
        self.tail.update(self.proof)
        for mutate in (
            lambda rows: rows[2]["item"].update(clientMessageId="other"),
            lambda rows: rows[3].update(item=fixture.PEER),
            lambda rows: rows[-1].pop("turnCompletionSha256"),
            lambda rows: rows[0].update(self.proof),
        ):
            doc = deepcopy(self.document)
            mutate(doc["page"]["entries"])
            with self.assertRaises(ValueError):
                self.read(doc)

    def test_all_pages_must_use_the_same_opt_in_and_agree_on_the_original_response(
        self,
    ):
        self.arrange(2001)
        self.assertEqual(self.read()["queueResponseSha256"], self.response)
        calls = [json.loads(line) for line in self.queries.read_text().splitlines()]
        self.assertEqual(
            [p["direction"] for p in calls], ["tail", "before", "before", "before"]
        )
        self.assertEqual([p["queueResponseFor"] for p in calls], [self.message] * 4)
        self.tail["queueResponseSha256"] = digest("different")
        with self.assertRaises(ValueError):
            self.read()
        for field in self.proof:
            self.tail.pop(field)
        with self.assertRaises(ValueError):
            self.read()
        self.tail.update(self.proof)
        self.document["page"]["entries"][-1].update(self.proof)
        with self.assertRaises(ValueError):
            self.read()


class LostResponse(fixture.ReviewFixture):
    lose_ack = True

    def test_closed_recovery_rechecks_the_same_separate_queue_response(self):
        self.seat.closed()
        self.recover_and_recheck()

    def test_recover_and_recheck_the_original_sdk_response_without_another_send(self):
        self.seat.committed()
        self.recover_and_recheck()

    def recover_and_recheck(self):
        self.assertEqual(self.seat.scan()[0]["status"], "reply_observed")
        state = self.seat.state()
        self.assertNotIn("review_send_sha256", state)
        record_queries(self.seat)
        path = self.seat.cli / "page.json"
        doc = json.loads(path.read_text())
        doc["feature"] = True
        path.write_text(json.dumps(doc))
        with self.assertRaises(ValueError):
            reply.recover_ack(self.project, self.goal, state, lambda: True)
        self.assertEqual(self.seat.state(), state)
        reserved = state["review_input"]
        ack = dict(
            activeTurnBehavior="queue", deliveryStatus="queued", messageId=reserved
        )
        expected = digest(json.dumps(ack, sort_keys=True, separators=(",", ":")))

        def supply(response):
            rows = doc["page"]["entries"]
            rows[-1].update(
                queueResponseSha256=response,
                queueResponseBindingSha256=binding(
                    "paseo.queue-response.v1",
                    "host",
                    doc["agent"]["id"],
                    reserved,
                    digest(rows[2]["item"]["text"]),
                    rows[-1]["turnCompletionSha256"],
                    response,
                ),
            )
            path.write_text(json.dumps(doc))

        supply(expected)
        reply.recover_ack(self.project, self.goal, state, lambda: True)
        self.assertTrue(state["review_send_recovered"])
        self.assertEqual(self.seat.state(), state)
        args = (self.project, self.goal, state["scope"], self.identity)
        self.assertEqual(reply.review_start(*args)["send_response_sha256"], expected)
        supply(digest("different response"))
        with self.assertRaises(ValueError):
            reply.review_start(*args)
        queries = (self.seat.cli / "queries").read_text().splitlines()
        self.assertEqual(
            [json.loads(q)["queueResponseFor"] for q in queries], [reserved] * 4
        )
        self.assertEqual(len((self.seat.cli / "requests").read_text().splitlines()), 1)

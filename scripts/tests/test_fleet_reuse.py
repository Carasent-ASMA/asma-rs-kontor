"""Two independently supervised goals on one disposable native seat."""

import json
import shutil
import unittest
from copy import deepcopy
from unittest.mock import patch
from uuid import UUID

import test_fleet_dispatch as fixture
import test_fleet_reply as bridge
from kontor_fleet import dispatch as d, watcher


NEXT = "test-1-again"
BRIEF = "DEV • TEST-1 • Confirm behavior\nCheck revised output."
ANCHOR = (
    "input_id",
    "input_sha256",
    "message_id",
    "result_sha256",
    "session_sha256",
    "turn_id",
    "first",
    "through",
    "terminal_footer_sha256",
)


def guidance(request):
    prompt = request["brief"] + "\n\nReturn evidence."
    return dict(
        goal_id=request["goal_id"],
        profile=fixture.DIGEST,
        level="structured" if request["goal_id"] == NEXT else "guided",
        prompt=prompt,
        prompt_hash=d._sha(prompt),
    )


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class SettledSeat(unittest.TestCase):
    host = {
        "provider_accounts": {
            "one": {"provider": "primary", "native_alias": "local", "serves": {"a": "a/b"}},
            "other": {"provider": "secondary", "native_alias": "old", "serves": {"b": "b/c"}},
        },
        "routes": {"primary": ["one"], "secondary": ["other"]},
    }

    def setUp(self):
        # Keep the real pins, result, lease and watch tables. Only routing and
        # guidance evaluation are synthetic, along with the CLI and SDK host.
        self.account = "one"
        resolve = fixture.Dispatch.resolve
        configure = fixture.Dispatch.setUp
        self.host = deepcopy(self.host)

        def enroll(owner):
            configure(owner)
            owner.host.write_text(json.dumps(self.host))

        self.enterContext(patch.object(fixture.Dispatch, "setUp", enroll))

        def route(owner, *args, **kwargs):
            result = resolve(owner, *args, **kwargs)
            return dict(result, binding_key=fixture.BINDING, account=self.account,
                        host_hash=d._sha(owner.host.read_text()))

        self.enterContext(patch.object(d.guidance, "_evaluate", guidance))
        seat = self.seat = bridge.NativeReply()
        self.addCleanup(seat.doCleanups)
        with (
            patch.object(fixture.Dispatch, "resolve", route),
            patch.object(fixture.Dispatch, "guide", staticmethod(d.guidance.prepare)),
        ):
            seat.setUp()
        self.owner = seat.owner
        self.page = seat.cli / "page.json"
        self.requests = seat.cli / "requests"
        self.enterContext(
            patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha("")))
        )
        self.enterContext(patch.object(d, "_paseo", self.paseo))

    def paseo(self, *args):
        self.assertNotIn(args[0], ("run", "send"))
        result = self.owner.paseo(*args)
        if args[0] == "ls" and "--label" in args:
            key, value = args[args.index("--label") + 1].split("=", 1)
            return [s for s in result if s["labels"].get(key) == value]
        return result

    def prepare(self, *, proof=True, settle=True, retire=True):
        seat = self.seat
        seat.write(
            bridge.READ,
            bridge.answer("First check complete."),
            alter=lambda doc: doc["page"].update(retirements=[]),
        )
        if proof:
            self.assertEqual(seat.finish()["status"], "reply_observed")
        else:
            seat.deliver()
            self.assertNotIn("reply_proof", seat.state())
        self.previous = seat.state()
        if settle:
            fields = dict(
                assignment_id=self.previous["attempts"][-1]["assignment_id"],
                executor="worker",
                verifier="independent",
                outcome="verified",
            )
            evidence = self.owner.root / "evidence"
            evidence.write_text(json.dumps(dict(fields, evidence={"check": "synthetic"})))
            report = self.owner.root / "report"
            report.write_text(json.dumps(dict(fields, evidence_path=str(evidence))))
            self.assertTrue(d.guidance.record(self.owner.root, report)["recorded"])
        if retire:
            d.supervision.retire(seat.project, fixture.GOAL)
            self.assertFalse(watcher.pending(seat.project))
        assignment = json.loads(self.owner.assignment.read_bytes())
        self.owner.assignment = self.owner.root / "next"
        self.owner.assignment.write_text(json.dumps(dict(assignment, goal_id=NEXT, brief=BRIEF)))

    def next_state(self):
        return d._read_state(self.seat.project, NEXT, observe=True)

    def assert_blocked(self):
        with self.assertRaises(ValueError):
            self.seat.deliver()
        self.assertFalse(self.requests.exists())
        self.assertEqual(self.seat.state(), self.previous)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])

    def test_successor_seals_only_the_new_turn_under_original_native_identity(self):
        self.prepare()
        seat = self.seat
        labels = deepcopy(seat.a["seat"]["labels"])
        before = json.loads(self.page.read_bytes())["page"]["entries"]
        seat.deliver()
        state = self.next_state()
        attempt = state["attempts"][-1]
        reuse = attempt["reuse"]
        previous = self.previous["reply_proof"]
        self.assertEqual(reuse["anchor"], {k: previous[k] for k in ANCHOR})
        self.assertEqual(reuse["agent_id"], seat.a["info"]["Id"])
        self.assertEqual(reuse["title"], d._sha(fixture.TITLE))
        self.assertEqual(reuse["labels"], labels)
        self.assertEqual(labels["operation"], fixture.GOAL)
        self.assertEqual(labels["guidance"], "guided")
        self.assertEqual(attempt["level"], "structured")
        self.assertNotEqual(attempt["assignment_id"], previous["assignment_id"])
        self.assertEqual(state["slot"], self.previous["slot"])
        self.assertNotEqual(state["recovery"]["watch"], self.previous["recovery"]["watch"])
        self.assertTrue(watcher.pending(seat.project))
        send = json.loads(self.requests.read_bytes())
        self.assertEqual(send["id"], reuse["agent_id"])
        self.assertEqual(send["text"], BRIEF + "\n\nReturn evidence.")
        message = send["options"]["messageId"]
        self.assertEqual(message, reuse["message_id"])
        self.assertEqual(UUID(message).version, 4)

        def append_turn(doc):
            doc["page"]["retirements"] = []
            entries = doc["page"]["entries"]
            entries[: len(before)] = before
            for entry in entries[len(before) :]:
                entry["turnId"] = "next-turn"

        seat.inputs = deepcopy(seat.a["rows"]) + [
            dict(type="user_message", text=send["text"], messageId=message, clientMessageId=message)
        ]
        seat.write(bridge.answer("Next check verified.", "next-return"), alter=append_turn)
        self.assertEqual(seat.finish()["status"], "reply_observed")
        state = self.next_state()
        proof = state["reply_proof"]
        self.assertEqual(proof["goal_id"], NEXT)
        self.assertEqual(proof["assignment_id"], attempt["assignment_id"])
        self.assertEqual(proof["input_sha256"], d._sha(send["text"]))
        self.assertEqual(proof["input_id"], message)
        self.assertEqual(proof["message_id"], "next-return")
        self.assertEqual(proof["first"], previous["through"] + 1)
        self.assertEqual(proof["session_sha256"], previous["session_sha256"])
        self.assertEqual(self.owner.deliver(observe=True)["reply_proof"], proof)
        self.assertNotIn(BRIEF.splitlines()[-1], json.dumps(state))
        self.assertEqual(seat.state(), self.previous)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertEqual(len(self.owner.agents), 1)
        self.assertEqual(json.loads(self.requests.read_bytes()), send)

    def test_lost_ack_never_releases_another_input(self):
        self.prepare()
        self.page.write_text(json.dumps(dict(json.loads(self.page.read_bytes()), loseAck=True)))
        self.assertEqual(self.seat.deliver()["status"], "uncertain")
        reserved = self.next_state()["attempts"][-1]["reuse"]["message_id"]
        self.assertEqual(self.seat.deliver()["status"], "uncertain")
        self.assertEqual(json.loads(self.requests.read_bytes())["options"]["messageId"], reserved)
        self.assertEqual(self.owner.sends, [fixture.PROMPT])
        self.assertEqual(len(self.owner.agents), 1)
        self.assertNotIn("reply_proof", self.next_state())

    def test_result_alone_cannot_replace_a_sealed_reply(self):
        self.prepare(proof=False)
        self.assert_blocked()

    def test_unsettled_goal_is_still_the_owner(self):
        self.prepare(settle=False)
        self.assert_blocked()

    def test_retirement_is_required_even_after_settlement(self):
        self.prepare(retire=False)
        self.assert_blocked()

    def test_no_current_watch_authority(self):
        self.prepare()
        self.seat.grant = None
        self.assert_blocked()

    def test_replaced_checkout_at_the_same_path_is_not_the_retired_seat(self):
        self.prepare()
        with patch.object(d.continuation, "snapshot", return_value=("new-checkout", d._sha(""))):
            self.assert_blocked()

    def test_new_enrollment_has_to_match_the_observed_session(self):
        self.prepare()
        enroll = d.continuation.enroll

        def changed(*args):
            return dict(enroll(*args), session=d._sha("changed"))

        with patch.object(d.continuation, "enroll", changed):
            self.assert_blocked()

    def test_replaced_checkout_between_enrollment_and_native_release(self):
        self.prepare()
        native = d.continuation._native

        def change(attempt, operation=None, *, reserve=None):
            if reserve:
                with patch.object(d.continuation, "snapshot", return_value=("other", d._sha(""))):
                    return native(attempt, operation, reserve=reserve)
            return native(attempt, operation)

        with patch.object(d.continuation, "_native", change):
            self.assert_blocked()
        self.assertFalse(watcher.pending(self.seat.project))

    def test_predecessor_slot_disappears_after_lookup_before_reservation(self):
        self.prepare()
        session = d.continuation.session

        def retire_slot(*args):
            evidence = session(*args)
            with d.guidance._history(self.seat.project) as db:
                db.execute("DELETE FROM slots WHERE goal=?", (fixture.GOAL,))
            return evidence

        with patch.object(d.continuation, "session", retire_slot):
            self.assert_blocked()

    def test_unrelated_host_alias_preserves_the_verified_seat(self):
        self.prepare()
        self.host["provider_accounts"]["other"].update(native_alias="new", serves={"b": "b/d"})
        self.owner.host.write_text(json.dumps(self.host))
        self.seat.deliver()
        self.assertEqual(self.next_state()["attempts"][0]["agent_id"], self.seat.a["info"]["Id"])
        self.assertEqual(self.seat.state(), self.previous)
        self.assertEqual(len(self.owner.agents), 1)

    def test_host_authority_or_shared_alias_change_requires_reconciliation(self):
        self.prepare()
        for account, changes in (
            ("one", {"credential": "different"}),
            ("other", {"native_alias": "local"}),
            ("other", {"provider": "primary"}),
            ("other", {"credential": "different"}),
        ):
            with self.subTest(account=account, changes=changes):
                value = deepcopy(self.host)
                value["provider_accounts"][account].update(changes)
                self.owner.host.write_text(json.dumps(value))
                self.assert_blocked()
        self.owner.host.write_text(json.dumps(dict(self.host, routes={})))
        self.assert_blocked()

    def legacy_seat(self):
        self.prepare()
        # Model the previous release's sealed record, which lacks the
        # provider projection. Never edit a live assignment to upgrade it.
        for key in ("seat_host", "seat_placement"):
            self.previous.pop(key)
        with d.guidance._history(self.seat.project) as db:
            db.execute("UPDATE dispatch SET body=? WHERE goal=?",
                       (json.dumps(self.previous), fixture.GOAL))

    def test_missing_legacy_seat_is_not_a_vacancy_after_alias_change(self):
        self.legacy_seat()
        self.host["provider_accounts"]["other"]["native_alias"] = "new"
        self.owner.host.write_text(json.dumps(self.host))
        with patch.dict(self.seat.a["seat"], workspaceId="other"):
            self.assert_blocked()

    def test_missing_legacy_seat_after_both_host_and_policy_change(self):
        self.legacy_seat()
        self.host["provider_accounts"]["other"]["native_alias"] = "new"
        self.owner.host.write_text(json.dumps(self.host))
        policy = self.owner.root / "orchestration/fleet.yml"
        policy.write_text("{} # unrelated comment")
        resolve = d.direct.resolve_direct

        def fresh(*args, **kw):
            return dict(resolve(*args, **kw), policy_hash=d._sha(policy.read_text()))

        with patch.object(d.direct, "resolve_direct", fresh):
            physical = self.seat.a["seat"]
            with patch.dict(physical, workspaceId="another"):
                self.assert_blocked()
            with patch.dict(physical, labels=dict(physical["labels"], role="other")):
                self.assert_blocked()
            with patch.dict(physical, id="gone"):
                self.assert_blocked()

    def test_retained_host_proves_only_the_original_seat(self):
        self.legacy_seat()
        old = self.owner.root / "retained"
        old.write_bytes(self.owner.host.read_bytes())
        self.host["provider_accounts"]["other"]["native_alias"] = "new"
        self.owner.host.write_text(json.dumps(self.host))
        self.assert_blocked()
        self.owner.place.write_text(json.dumps(dict(self.owner.placement,
                                                   previous_host_file=str(old))))
        original = old.read_bytes()
        old.write_bytes(original + b" ")
        self.assert_blocked()
        old.write_bytes(original)
        with patch.dict(self.seat.a["seat"], workspaceId="other"):
            self.assert_blocked()
        with patch.dict(self.host, routes={}):
            self.owner.host.write_text(json.dumps(self.host))
            self.assert_blocked()
        self.owner.host.write_text(json.dumps(self.host))
        self.seat.deliver()
        self.assertEqual(self.next_state()["attempts"][0]["agent_id"], self.seat.a["info"]["Id"])
        self.assertEqual(self.seat.state(), self.previous)
        self.assertEqual(len(self.owner.agents), 1)

    def test_unrelated_host_update_cannot_hide_a_missing_occupant(self):
        self.prepare()
        self.host["provider_accounts"]["other"]["native_alias"] = "new"
        self.owner.host.write_text(json.dumps(self.host))
        with patch.dict(self.seat.a["seat"], workspaceId="other"):
            self.assert_blocked()

    def test_same_provider_but_different_account(self):
        self.prepare()
        self.account = "two"
        self.assert_blocked()

    def test_busy_or_foreign_owner(self):
        self.prepare()
        with patch.dict(self.seat.a["seat"], status="running"):
            self.assert_blocked()
        with patch.dict(self.seat.a["info"], ParentAgentId="other"):
            self.assert_blocked()

    def test_changed_reply_or_native_footer(self):
        self.prepare()
        with patch.dict(self.seat.a["rows"][-1], text="edited"):
            self.assert_blocked()
        doc = json.loads(self.page.read_bytes())
        doc["page"]["entries"][-1]["turnMetrics"][0]["value"] = "other"
        self.page.write_text(json.dumps(doc))
        self.assert_blocked()

    def test_intervening_role_must_release_the_checkout_before_the_same_seat_returns(self):
        self.prepare()
        # A verifier owns the workspace between two implementation turns.
        # Its independent settlement cannot replace the implementer's proof.
        project = self.seat.project
        other = dict(revision=0, slot=self.previous["slot"], attempts=[{"agent_id": "other"}])
        d._save(project, "other-goal", other, "placing")
        self.assert_blocked()
        with d.guidance._history(project) as db:
            db.execute(
                "INSERT INTO pins (assignment_id, goal_id) VALUES (?, ?)",
                ("check", "other-goal"),
            )
            db.execute(
                "INSERT INTO results (assignment_id, outcome, evidence_hash) VALUES (?,?,?)",
                ("check", "verified", d._sha("other-check")),
            )
        self.seat.deliver()
        attempt = self.next_state()["attempts"][-1]
        self.assertEqual(
            attempt["reuse"]["anchor"]["input_id"], self.previous["reply_proof"]["input_id"]
        )
        self.assertEqual(len(self.owner.agents), 1)
        self.assertEqual(
            json.loads(self.requests.read_bytes())["options"]["messageId"],
            attempt["reuse"]["message_id"],
        )

    def test_proven_withheld_gate_releases_watch_and_retries_one_reservation(self):
        self.prepare()
        calls = []
        native = d.continuation._native

        def expires(attempt, operation=None, *, reserve=None):
            if reserve:
                calls.append(operation["messageId"])
                reserve()()
                return {"withheld": True}
            return native(attempt, operation)

        with patch.object(d.continuation, "_native", expires):
            self.assert_blocked()
        self.assertFalse(watcher.pending(self.seat.project))
        self.assertEqual(self.next_state()["phase"], "placing")
        self.seat.deliver()
        sent = json.loads(self.requests.read_bytes())["options"]["messageId"]
        self.assertEqual(calls, [sent])
        self.assertTrue(watcher.pending(self.seat.project))

    def test_retained_session_cannot_become_vacant_through_label_or_workspace_drift(self):
        self.prepare()
        physical = self.seat.a["seat"]
        for changes in (
            {"labels": dict(physical["labels"], role="different")},
            {"labels": {k: v for k, v in physical["labels"].items() if k != "role"}},
            {"workspaceId": "another"},
        ):
            with self.subTest(changes=changes), patch.dict(physical, changes):
                self.assert_blocked()
        self.assertFalse(watcher.pending(self.seat.project))

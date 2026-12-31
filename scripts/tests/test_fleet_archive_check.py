"""Archive eligibility uses the real Fleet reader and a disposable project only."""

import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import test_fleet_lead_goal as fixture
from kontor_fleet import __main__ as cli
from kontor_fleet import archive_check, delivery, guidance, supervision

LEAD = "11111111-1111-4111-8111-111111111111"
WORKER = "22222222-2222-4222-8222-222222222222"
READY = "33333333-3333-4333-8333-333333333333"


class ArchiveCheck(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ, XDG_STATE_HOME=str(self.root), KONTOR_CONFIG_DIR=""))
        project = self.root / "config"
        (project / "orchestration").mkdir(parents=True)
        (project / "orchestration/orchestration.yml").write_text(
            "schema_version: 1\nproject: {key: SYN, resource_roots: {catalog: example}}\n"
        )
        self.project = guidance._config(project)[0]
        path = self.root / "kontor/projects" / self.project
        path.mkdir(parents=True)
        (path / "source.json").write_text(json.dumps(dict(source="local", config_dir=str(project))))

    def ledger(self):
        with guidance._history(self.project) as db:
            db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
            db.execute("CREATE TABLE slots (slot TEXT PRIMARY KEY, goal TEXT)")
            db.execute("CREATE TABLE supervised (goal TEXT PRIMARY KEY, request TEXT)")
            db.execute("INSERT INTO dispatch VALUES ('open', 1, ?)", (json.dumps(dict(
                phase="sending", parent_delivery=True, attempts=[dict(agent_id=WORKER, parent_input=dict(owner=LEAD))]
            )),))

    def test_enrolled_cli_preserves_order_and_does_not_write(self):
        self.ledger()

        def files():
            return {path: (path.stat().st_mtime_ns, path.read_bytes()) for path in self.root.rglob("*") if path.is_file()}
        before = files()
        output = io.StringIO()
        args = ["kontor-fleet", "archive-check", "--lead", LEAD, "--agent", WORKER, "--agent", READY]
        with patch.object(sys, "argv", args), contextlib.redirect_stdout(output):
            self.assertEqual(cli.main(), 0)
        answer = json.loads(output.getvalue())
        self.assertEqual((answer["status"], answer["lead"]), ("ok", LEAD))
        blocked, ready = answer["agents"]
        self.assertEqual((blocked["id"], blocked["eligible"]), (WORKER, False))
        self.assertTrue(blocked["reason"])
        self.assertEqual(ready, dict(id=READY, eligible=True, assigned=False, reason=""))
        self.assertEqual(files(), before)

    def test_transient_contention_rechecks_the_ledger_and_persistent_contention_still_holds(self):
        self.ledger()
        busy = delivery.Hold("ledger_busy", "Retry after the transaction.")
        with patch.object(archive_check.time, "sleep") as wait:
            with patch.object(delivery, "_snapshot", side_effect=[busy, delivery._snapshot(self.project)]):
                rows = archive_check.report(self.project, LEAD, [READY, WORKER])["agents"]
                self.assertEqual([row["eligible"] for row in rows], [True, False])
                wait.assert_called_once()
            with patch.object(delivery, "_snapshot", side_effect=busy) as read:
                with self.assertRaises(delivery.Hold):
                    archive_check.report(self.project, LEAD, [READY])
                self.assertEqual(read.call_count, 4)

    def test_unknown_history_and_ambiguous_requests_fail_closed(self):
        with self.assertRaises(ValueError):
            archive_check.report(self.project, LEAD, [READY])
        self.assertFalse((self.root / "kontor/guidance").exists())
        self.ledger()
        for ids in ([], [LEAD], [READY, READY], ["not an id"]):
            with self.assertRaises(ValueError):
                archive_check.report(self.project, LEAD, ids)
        with guidance._history(self.project) as db:
            db.execute("DROP TABLE slots")
        with self.assertRaises(ValueError):
            archive_check.report(self.project, LEAD, [READY])

    def test_an_unresolved_provider_move_is_not_a_readiness_session(self):
        self.ledger()
        with guidance._history(self.project) as db:
            db.execute("CREATE TABLE provider_moves (goal TEXT PRIMARY KEY, original TEXT, worker TEXT)")
            db.execute("INSERT INTO provider_moves VALUES ('open', ?, ?)", (WORKER, READY))
        rows = archive_check.report(self.project, LEAD, [WORKER, READY])["agents"]
        self.assertEqual([row["eligible"] for row in rows], [False, False])

    def test_only_verified_closure_after_all_watches_retire(self):
        f = fixture.LeadGoal()
        f.setUp()
        self.addCleanup(f.doCleanups)
        f.begin()
        f.plan()
        f.case.start()
        project, lead, worker = f.h.project, f.lead, f.case.worker
        # Observe the real synthetic writer turn before its separate settlement.
        sdk = f.h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_bytes()

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            f.h.terminal_event(worker, "Implementation ready.")
            return f.suite.wait(state, attempt, labels, rows, 8)

        try:
            with patch.object(fixture.dispatch.reply, "wait", new=complete):
                self.assertEqual(f.case.deliver()["status"], "reply_observed")
        finally:
            sdk.write_bytes(original)
        with patch.object(f.h, "finish"):  # Already finished by the terminal event.
            f.suite.settle(f.case.root, 0)

        def eligible(*agents, owner=lead):
            return [row["eligible"] for row in archive_check.report(project, owner, agents)["agents"]]

        self.assertEqual(eligible(worker), [False])
        qa, aud = f.checked("QA"), f.checked("AUD")
        self.assertEqual(f.finish(qa, aud)["status"], "done")
        with delivery._snapshot(project) as db:
            states = {goal: json.loads(body) for goal, body in db.execute("SELECT goal,body FROM dispatch ORDER BY rowid")}
            self.assertTrue(db.execute("SELECT 1 FROM slots").fetchone())
        agents = [state["attempts"][-1]["agent_id"] for state in states.values()]
        self.assertEqual(eligible(*agents), [False] * 3)
        for order in states:
            supervision.retire(project, order)
        rows = archive_check.report(project, lead, agents)["agents"]
        self.assertTrue(all(row["eligible"] and row["assigned"] for row in rows))
        for row, order in zip(rows, states, strict=True):
            self.assertEqual(row["settledOrders"], [order])
            turn = f.h.world.agents[row["id"]]["entries"][-1]["turnId"]
            self.assertEqual(row["settledTurnIds"], [turn])
        self.assertEqual(eligible(worker, owner=READY), [False])
        writer = states[f.case.root]
        proof = writer["reply_proof"]
        for invalid in (None, dict(proof, turn_id="other-turn"), states[list(states)[1]]["reply_proof"]):
            with guidance._history(project) as db:
                db.execute("UPDATE dispatch SET body=? WHERE goal=?",
                           (json.dumps(dict(writer, reply_proof=invalid)), f.case.root))
            row = archive_check.report(project, lead, [worker])["agents"][0]
            self.assertFalse(row["eligible"])
            self.assertNotIn("settledTurnIds", row)
            self.assertNotIn("settledOrders", row)
        with guidance._history(project) as db:
            db.execute("UPDATE dispatch SET body=? WHERE goal=?", (json.dumps(writer), f.case.root))
        record = delivery._folder() / (states[f.case.root]["delivery"]["id"] + ".json")
        saved = json.loads(record.read_text())
        for status in ("revoked", "active", "paused", "stopped"):
            record.write_text(json.dumps(dict(saved, status=status)))
            self.assertEqual(eligible(worker), [False])
        record.write_text(json.dumps(saved))
        with guidance._history(project) as db:
            db.execute("INSERT INTO slots VALUES ('conflicting-slot', ?)", (f.case.root,))
        self.assertEqual(eligible(worker), [False])
        with guidance._history(project) as db:
            db.execute("DELETE FROM slots WHERE slot='conflicting-slot'")

        # Simulate independently retained obligations in this disposable ledger.
        with guidance._history(project) as db:
            past = dict(phase="sending", parent_delivery=True, attempts=[dict(agent_id=worker, parent_input=dict(owner=lead))])
            db.execute("INSERT INTO dispatch VALUES ('earlier', 1, ?)", (json.dumps(past),))
        self.assertEqual(eligible(worker), [False])
        with guidance._history(project) as db:
            db.execute("DELETE FROM dispatch WHERE goal='earlier'")
            db.execute("CREATE TABLE verification_delegations (assignment_id TEXT, audit_goal TEXT, accepted_receipt TEXT)")
            db.execute("INSERT INTO verification_delegations VALUES (?, ?, NULL)",
                       (json.loads(qa.read_text())["assignment_id"], list(states)[-1]))
        self.assertEqual(eligible(*agents), [False] * 3)
        with guidance._history(project) as db:
            db.execute("DELETE FROM verification_delegations")
            db.execute("""INSERT INTO reassessments
                SELECT 1,assignment_id,evidence_hash,'changed','payload','request' FROM results WHERE assignment_id=?""",
                       (json.loads(qa.read_text())["assignment_id"],))
        self.assertEqual(eligible(*agents), [False, False, True])

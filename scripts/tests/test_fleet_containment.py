"""An unknown operation is never a verdict. Disposable local target and synthetic native host."""

import json
import os
import subprocess
import sys
from pathlib import Path
import unittest
import uuid
from unittest.mock import patch

import test_fleet_lead_goal as fixture
import test_fleet_supervised_corrections as host
from kontor_fleet import delegation, delivery, dispatch, guidance, reconciliation, team


class Containment(unittest.TestCase):
    resources = ("write", "send", "merge", "release", "charge")

    def setUp(self):
        self.g = g = fixture.LeadGoal()
        g.setUp()
        self.addCleanup(g.doCleanups)
        self.h, self.c = h, c = g.h, g.case
        self.enterContext(patch.object(team, "_supervisor", return_value=g.watch))
        g.begin(**({"limit": {"runs": 1}} if self._testMethodName == "test_budget_is_not_reset" else {}))
        g.plan()
        self.original = state = c.start()
        self.assignment = state["attempts"][-1]["assignment_id"]
        self.replacement = "recover-" + self.assignment
        self.placement = c.place
        self.next_job = h.root / "successor.json"
        self.next_job.write_text(json.dumps(dict(json.loads(c.job.read_text()), goal_id=self.replacement)))
        self.checker = str(uuid.uuid4())
        self.control = h.root / "control"
        self.control.mkdir(mode=0o700)
        self.folder = self.control / guidance._hash([h.project, self.assignment])
        self.folder.mkdir(mode=0o700)
        self.enterContext(patch.object(reconciliation, "_recovery_root", create=True,
                                       return_value=(self.control, os.getuid())))
        self.request = h.root / "request.json"
        self.request.write_text(json.dumps(dict(kind="contain-attempt-v1", assignment_id=self.assignment)))
        self.old = {name: self.channel() for name in self.resources}
        self.new = {name: self.channel() for name in self.resources}

    def channel(self):
        rx, tx = os.pipe()
        read, write = os.fdopen(rx, "rb", buffering=0), os.fdopen(tx, "wb", buffering=0)
        self.addCleanup(read.close)
        self.addCleanup(write.close)
        return read, write

    def protect(self, exposed=None):
        h, state = self.h, self.original
        origin = h.root / "source-repo"
        # A real, unprivileged old process keeps its original cwd and handles.
        descriptors = [self.old[name][1].fileno() for name in self.resources]
        code = """
import os, sys
for command in sys.stdin:
    denied = []
    for channel in sys.argv[1:]:
        try:
            os.write(int(channel), b"X")
        except BrokenPipeError:
            denied.append(channel)
    with open("stale-output", "w") as stale:
        stale.write("still active")
    print(len(denied), flush=True)
"""
        self.process = subprocess.Popen([sys.executable, "-IB", "-c", code, *map(str, descriptors)],
                                        cwd=h.cwd, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        pass_fds=descriptors)
        self.addCleanup(self.close_process)
        self.prior = h.root / "retained"
        h.git_at(origin, "worktree", "move", str(h.cwd), str(self.prior))
        h.git_at(origin, "worktree", "add", "-q", "-b", "isolated", str(h.cwd), h.original_commit)
        self.assertNotEqual(self.prior.stat().st_ino, h.cwd.stat().st_ino)
        # The provider disappears from the native inventory. The old handle still works.
        self.orphan = h.world.agents.pop(self.c.worker)
        h.world.parents[self.checker] = h.world.parent(self.checker, "independent-control")
        h.world.write()
        self.assertEqual(self.orphan["status"], "running")
        self.old["charge"][1].write(b"1")
        self.assertEqual(self.old["charge"][0].read(1), b"1")
        effect = state["delivery"]["effect"]
        bundle = h.root / "successor-bundle"
        digest, directive = host.write_swe_bundle(bundle, cwd=h.cwd, commit=h.original_commit,
                                                  workspace=h.workspace, workspace_commit=h.workspace_commit)
        self.placement = h.write_placement(self.replacement, commit=h.original_commit, bundle=bundle,
                                           digest=digest, expires=self.c.hard)
        fields = json.loads(self.next_job.read_text())
        fields["brief"] = fields["brief"].rsplit("\n", 1)[0] + "\n" + directive
        self.next_job.write_text(json.dumps(fields))
        place = dispatch._resolved_place(self.placement, dispatch._policy(h.root, host.BINDING_SWE, "SWE"),
                                         project=h.project, role="SWE", order=self.replacement)
        self.grant = dict(schema="kontor/recovery@1", assignment_id=self.assignment,
                          project=h.project, reservation=guidance._hash(state), checker=self.checker,
                          replacement=self.replacement, watch=state["watch_intent"],
                          scope=state["delivery"]["scope"], original=state["swe_identity"],
                          quarantine=str(self.prior), destination=dispatch._check_verified_qa(place),
                          next_scope=delivery._scope(fields, place))
        self.sources = {name: dict(operation=effect, status="unavailable" if name != "target" else "inconclusive",
                                   receipt=guidance._hash([name, effect])) for name in ("native", "provider", "target")}
        self.targets = {}
        for name, (reader, writer) in self.old.items():
            if name != exposed:
                reader.close()  # Revoke access at the target, independently of the old process.
            self.targets[name] = dict(operation=effect, generation=2, rejected=reader.closed,
                                      target=guidance._hash([name, self.grant["destination"]]),
                                      receipt=guidance._hash([name, effect, 2]),
                                      prior="debited" if name == "charge" else "absent")
        self.assertEqual(self.probe(), 5 - int(bool(exposed)))
        if exposed:
            self.assertEqual(self.old[exposed][0].read(1), b"X")
        self.publish()

    def probe(self):
        self.assertIsNone(self.process.poll())
        self.process.stdin.write("probe\n")
        self.process.stdin.flush()
        return int(self.process.stdout.readline())

    def close_process(self):
        self.process.stdin.close()
        self.process.wait(timeout=5)
        self.process.stdout.close()

    def publish(self):
        self.grant.update(generation=2, readback=guidance._hash([self.sources, self.targets]))
        docs = [self.grant, self.sources, self.targets]
        for file, data in zip(("grant", "sources", "targets"), docs):
            p = self.folder / (file + ".json")
            p.write_text(json.dumps(data))
            p.chmod(0o600)
        marker = "CONTAIN-ATTEMPT-V1 " + guidance._hash(docs)
        w = self.h.world
        w.lead_chats[self.checker] = [dict(type="assistant_message", text=marker, messageId=str(uuid.uuid4()))]
        w.write()

    def record(self, checker=None):
        with patch.dict(os.environ, PASEO_AGENT_ID=checker or self.checker):
            return guidance.record(self.h.root, self.request)

    def preview(self):
        return delivery.preflight(self.h.root, host.BINDING_SWE,
                                  self.next_job, self.placement)

    def test_protected_replacement_and_replay(self):
        self.protect()
        print("prior reservation", self.preview())
        recovery = self.record()
        with delivery._snapshot(self.h.project) as db:
            self.assertIsNone(guidance._settlement(db, self.assignment))
        self.assertEqual(recovery["status"], "contained")
        self.assertEqual(recovery["outcome"], "unknown")
        self.assertEqual(recovery["replacement"], self.replacement)
        self.assertEqual(self.cold()["replacement"], self.replacement)
        self.assertEqual(self.preview()["status"], "ready")
        self.assertEqual(self.sweep()[0]["outcome"], "unknown")
        self.h.world.lose_order_ack = True
        for _ in range(2):
            self.assertEqual(self.h.deliver(self.next_job, self.placement)["status"], "accepted")
            self.h.world.process_requests()
            self.h.world.lose_order_ack = False
        worker = self.h.state(self.replacement)["attempts"][-1]["agent_id"]
        self.assertNotEqual(worker, self.c.worker)
        self.assertEqual(sum(m["kind"] == "order" for m in self.h.world.agents[worker]["messages"]), 1)
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            self.assertEqual(delegation.accept(self.h.root, self.replacement, self.g.watch)["role"], "SWE")
        self.assertEqual(self.c.charges(), 2)
        for name in self.resources:
            with self.assertRaises(BrokenPipeError):
                self.old[name][1].write(b"Y")
            self.new[name][1].write(b"1")
            self.assertEqual(self.new[name][0].read(1), b"1")
        self.assertEqual(self.probe(), 5)
        self.assertEqual((self.prior / "stale-output").read_text(), "still active")
        self.assertFalse((self.h.cwd / "stale-output").exists())
        self.c.worker = worker
        self.g.suite.settle(self.replacement, 1)
        self.assertEqual(self.h.state(self.c.root), self.original)
        with delivery._snapshot(self.h.project) as db:
            self.assertFalse(db.execute("SELECT 1 FROM results WHERE assignment_id=?", (self.assignment,)).fetchone())
        self.assertNotEqual(self.g.goal()["status"], "done")
        with self.assertRaises(ValueError):
            self.h.record(self.c.root, outcome="verified", executor=self.original["attempts"][0]["agent_id"],
                          evidence={"revision": self.g.suite.commit})
        with delivery._snapshot(self.h.project) as db:
            writer = delivery.lifecycle._writer(db, self.original["delivery"]["id"], "SYN-2")
            self.assertEqual(writer[2], worker)
        self.sources["provider"].update(status="late_objection", receipt="f"*64)
        self.publish()
        self.assertEqual(self.cold()["reason"], "late_evidence")
        self.assertEqual(self.cold()["reason"], "late_evidence")
        with delivery._snapshot(self.h.project) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM late_evidence").fetchone(), (1,))
            with self.assertRaises(delivery.Hold):
                delivery.lifecycle._writer(db, self.original["delivery"]["id"], "SYN-2")
        self.assertEqual(self.c.charges(), 2)

    def cold(self):
        code = """
import json, os, sys
from pathlib import Path
from unittest.mock import patch
sys.path.insert(0, sys.argv[1])
from kontor_fleet import guidance, reconciliation
with patch.object(reconciliation, "_recovery_root", return_value=(Path(sys.argv[2]), os.getuid())):
    print(json.dumps(guidance.record(Path(sys.argv[3]), Path(sys.argv[4]))))
"""
        command = [sys.executable, "-IB", "-c", code, str(Path(guidance.__file__).resolve().parents[1]),
                   str(self.control), str(self.h.root), str(self.request)]
        result = self.h.world.real_run(command, check=True, capture_output=True, text=True, timeout=20)
        return json.loads(result.stdout)

    def test_missing_power_holds_without_releasing_anything(self):
        self.assertEqual(self.preview()["reason"], "checkout_occupied")
        events = set()
        for notify in (True, False):
            with self.assertRaises(delivery.Hold) as exc:
                self.record()
            fact = exc.exception.fact
            self.assertEqual(fact["reason"], "administrative_power_missing")
            self.assertEqual(fact["notify"], notify)
            events.add(fact["event"])
        self.assertEqual(len(events), 1)
        import contextlib
        import io
        from kontor_fleet import __main__ as cli

        output = io.StringIO()
        with (patch.object(sys, "argv", ["kontor-fleet", "--config-dir", str(self.h.root), "result",
                                         "--result", str(self.request)]),
              patch.object(cli, "run", side_effect=lambda _: self.record()),
              contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO())):
            self.assertEqual(cli.main(), 1)
        receipt = json.loads(output.getvalue())
        self.assertEqual((receipt["notify"], receipt["event"]), (False, events.pop()))
        with self.assertRaises(ValueError):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.c.charges(), 1)

    def test_partial_isolation_and_self_certification_hold(self):
        self.protect("charge")
        for owner in (self.g.lead, self.c.worker, self.checker):
            with self.assertRaises(ValueError):
                self.record(owner)
        self.assertEqual(self.c.charges(), 1)

    def test_independent_checker_and_complete_sources(self):
        self.protect()
        # An arbitrary recovery identity, even a live direct session, is insufficient.
        actual = self.checker
        for checker in (self.g.lead, self.c.worker):
            if checker == self.c.worker:
                self.h.world.parents[checker] = self.h.world.parent(checker, "builder-turned-checker")
            self.checker = self.grant["checker"] = checker
            self.publish()
            with self.assertRaisesRegex(ValueError, "containment_unproven"):
                self.record(checker)
        del self.h.world.parents[self.c.worker]
        self.checker = self.grant["checker"] = actual
        self.publish()
        self.h.world.lead_chats[self.checker][-1]["text"] = "I approve."
        self.h.world.write()
        with self.assertRaisesRegex(ValueError, "containment_unproven"):
            self.record()
        for reader in self.sources:
            previous = self.sources[reader]["status"]
            self.sources[reader]["status"] = "timeout"
            self.publish()
            with self.assertRaisesRegex(ValueError, "containment_unproven"):
                self.record()
            self.sources[reader]["status"] = previous
        for action in self.targets:
            self.targets[action]["rejected"] = False
            self.publish()
            with self.assertRaisesRegex(ValueError, "containment_unproven"):
                self.record()
            self.targets[action]["rejected"] = True
        self.publish()
        self.assertEqual(self.record()["status"], "contained")
        self.assertEqual(self.c.charges(), 1)

    def test_replacement_cannot_change_scope_or_restart_after_revocation(self):
        self.protect()
        self.record()
        request = self.next_job.read_text()
        fields = json.loads(request)
        fields["brief"] = fields["brief"].replace("Do the work", "Do other work")
        self.next_job.write_text(json.dumps(fields))
        self.assertEqual(self.preview()["status"], "held")
        with self.assertRaises(ValueError):
            self.h.deliver(self.next_job, self.placement)
        self.next_job.write_text(request)
        self.targets["merge"]["prior"] = "unresolved"
        self.publish()
        self.assertEqual(self.preview()["status"], "held")
        with self.assertRaises(ValueError):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_administrator_change_is_rechecked_before_authorization(self):
        self.protect()
        with patch.object(self.g.watch, "registration", side_effect=[self.g.h.world.grant, None]):
            with self.assertRaises(ValueError):
                self.record()
        self.assertEqual(self.preview()["reason"], "checkout_occupied")
        self.assertEqual(self.c.charges(), 1)

    def sweep(self):
        from kontor_fleet import supervision
        grant = self.h.world.grant
        return self.g.outside(supervision.sweep, self.h.root, lambda *_: None, lambda *_: grant,
                              watch_grant=lambda *_: grant)

    def test_pause_blocks_replacement(self):
        self.protect()
        self.record()
        self.g.tap("pause")
        with self.assertRaises(ValueError):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_budget_is_not_reset(self):
        self.protect()
        self.record()
        with self.assertRaisesRegex(ValueError, "goal_limit"):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_readback_and_checkout_fences(self):
        self.protect()
        self.h.world.agents[self.c.worker] = self.orphan
        self.h.world.write()
        with self.assertRaisesRegex(ValueError, "containment_unproven"):
            self.record()
        del self.h.world.agents[self.c.worker]
        self.h.world.write()
        path = self.folder / "targets.json"
        path.chmod(0o666)
        with self.assertRaisesRegex(ValueError, "administrative_power_missing"):
            self.record()
        self.publish()
        path.rename(self.h.root / "moved")
        path.symlink_to(self.h.root / "moved")
        with self.assertRaisesRegex(ValueError, "administrative_power_missing"):
            self.record()
        path.unlink()
        self.grant["quarantine"] = str(self.h.cwd)
        self.publish()
        with self.assertRaisesRegex(ValueError, "containment_unproven"):
            self.record()
        self.assertEqual(self.c.charges(), 1)

    def test_bounded_exclusion_and_reservation_orders(self):
        from copy import deepcopy
        from itertools import permutations, product
        from kontor_fleet import containment

        self.protect()
        docs = [self.grant, self.sources, self.targets]
        target = self.original["delivery"]
        for revoked in product((True, False), repeat=len(self.resources)):
            for changed in (True, False):
                grant, sources, effects = deepcopy(docs)
                for name, denied in zip(self.resources, revoked):
                    effects[name]["rejected"] = denied
                if changed:
                    effects["send"]["target"] = "0"*64
                grant["readback"] = guidance._hash([sources, effects])
                try:
                    containment._evidence(self.h.project, self.assignment, self.original, [grant, sources, effects])
                except delivery.Hold:
                    self.assertFalse(all(revoked) and not changed)
                else:
                    self.assertTrue(all(revoked) and not changed)
        self.record()
        # Both reservation orders with retries, reopened ledgers and a late
        # objection before, between or after them. Use the real lineage gate.
        for order in permutations((self.replacement, "another-writer")):
            for objection in range(5):
                self.sources["target"]["status"] = "inconclusive"
                self.publish()
                for index, contender in enumerate(order * 2):
                    if index == objection:
                        self.sources["target"]["status"] = "disputed"
                        self.publish()
                    with delivery._snapshot(self.h.project) as db:
                        args = (db, target["id"], target["task"], contender, None)
                        if contender == self.replacement and index < objection:
                            delivery._lineage(*args)
                        else:
                            with self.assertRaises(delivery.Hold):
                                delivery._lineage(*args)
                        delivery._lineage(db, target["id"], "SYN-3", "other", None)
                        self.assertIsNone(guidance._settlement(db, self.assignment))
        self.assertEqual(self.c.charges(), 1)

    def test_recheck_target_after_reservation_before_send(self):
        self.protect()
        self.record()
        earlier = self.h.world.requests()
        send = dispatch.reply.send

        def change(*args):
            self.targets["charge"]["rejected"] = False
            self.publish()
            return send(*args)

        with patch.object(dispatch.reply, "send", side_effect=change), self.assertRaises(ValueError):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.h.world.requests(), earlier)
        self.assertEqual(self.c.charges(), 2)
        state = self.h.state(self.replacement)
        self.assertNotEqual(state["phase"], "accepted")
        self.assertEqual(self.cold()["reason"], "late_evidence")
        with self.assertRaises(ValueError):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.h.state(self.replacement)["attempts"][-1]["nonce"], state["attempts"][-1]["nonce"])
        self.assertEqual(self.c.charges(), 2)

    def test_original_work_cannot_be_dropped_by_a_platform_rebind(self):
        self.protect()
        fields = json.loads(self.next_job.read_text())
        fields["brief"] = fields["brief"].replace("Do the work", "Change the acceptance scope")
        self.next_job.write_text(json.dumps(fields))
        place = dispatch._resolved_place(self.placement, dispatch._policy(self.h.root, host.BINDING_SWE, "SWE"),
                                         project=self.h.project, role="SWE", order=self.replacement)
        # Even a protected resource grant cannot change the approved task.
        self.grant["next_scope"] = delivery._scope(fields, place)
        self.publish()
        self.record()
        self.assertEqual(self.preview()["reason"], "containment_unproven")
        with self.assertRaisesRegex(ValueError, "containment_unproven"):
            self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_overlap_same_record_reuses_committed_observation(self):
        """Both callers saw no record. The delayed caller reaches the owner after commit."""
        from concurrent.futures import ThreadPoolExecutor
        from threading import Event, current_thread, main_thread
        from kontor_fleet import supervision

        self.protect()
        reached, resume = Event(), Event()
        acquire = supervision.owner

        def delayed(project, order, *args, **kwargs):
            if current_thread() is not main_thread() and order == self.c.root:
                reached.set()
                self.assertTrue(resume.wait(30))
            return acquire(project, order, *args, **kwargs)

        with patch.dict(os.environ, PASEO_AGENT_ID=self.checker), patch.object(supervision, "owner", delayed):
            with ThreadPoolExecutor(max_workers=1) as pool:
                second = pool.submit(guidance.record, self.h.root, self.request)
                try:
                    self.assertTrue(reached.wait(30))
                    first = guidance.record(self.h.root, self.request)
                finally:
                    resume.set()
                self.assertEqual(second.result(timeout=30), first)
        self.assertEqual(first["status"], "contained")
        self.assertEqual(self.cold(), first)
        with delivery._snapshot(self.h.project) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM contained").fetchone(), (1,))
            self.assertIsNone(guidance._settlement(db, self.assignment))
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_expired_original_ceiling_does_not_grant_replacement(self):
        self.protect()
        ceiling = delivery._utc(self.original["delivery"]["ceiling"])
        with patch.object(delivery, "now", return_value=ceiling):
            with self.assertRaises(delivery.Hold) as held:
                self.record()
            self.assertEqual(held.exception.fact["reason"], "hard_deadline")
        self.assertEqual(self.preview()["reason"], "checkout_occupied")
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_contained_attempt_cannot_start_replacement_after_expiry(self):
        self.protect()
        self.assertEqual(self.record()["status"], "contained")
        ceiling = delivery._utc(self.original["delivery"]["ceiling"])
        with patch.object(delivery, "now", return_value=ceiling):
            with self.assertRaises(ValueError):
                self.h.deliver(self.next_job, self.placement)
        self.assertEqual(self.c.charges(), 1)
        self.assertFalse(self.h.world.agents)

    def test_recovery_only_covers_first_writer_attempt(self):
        from contextlib import closing
        import sqlite3
        from kontor_fleet import containment

        # Exercise the read predicate against synthetic orders in a private copy.
        with closing(sqlite3.connect(":memory:")) as copy:
            with delivery._snapshot(self.h.project) as db:
                db.backup(copy)
            self.assertEqual(containment._original(copy, self.assignment)[0], self.original)
            for change in ("follows", "component", "earlier_attempt", "correction"):
                state = json.loads(json.dumps(self.original))
                if change == "earlier_attempt":
                    state["attempts"].insert(0, dict(state["attempts"][0], nonce="earlier"))
                elif change == "correction":
                    state["attempts"][0]["correction"] = True
                else:
                    state["delivery"][change] = {"assignment": "a" * 64} if change == "follows" else "module"
                copy.execute("UPDATE dispatch SET body=? WHERE goal=?",
                             (json.dumps(state, sort_keys=True), self.c.root))
                with self.subTest(change=change), self.assertRaises(delivery.Hold):
                    containment._original(copy, self.assignment)

    def test_replacement_grant_cannot_switch_writer_task(self):
        from kontor_fleet import containment

        self.protect()
        fields = json.loads(self.next_job.read_text())
        place = dispatch._resolved_place(self.placement, dispatch._policy(self.h.root, host.BINDING_SWE, "SWE"),
                                         project=self.h.project, role="SWE", order=self.replacement)
        place["task"] = "SYN-999"
        self.grant["next_scope"] = delivery._scope(fields, place)
        self.publish()
        self.record()
        with delivery._snapshot(self.h.project) as db, self.assertRaises(delivery.Hold):
            containment.allows(db, self.c.root, self.replacement, preview=(fields, place))

    def test_replacement_fence_requires_original_work_key(self):
        from kontor_fleet import containment

        self.protect()
        self.record()
        self.h.deliver(self.next_job, self.placement)
        state = self.h.state(self.replacement)
        with delivery._snapshot(self.h.project) as db:
            containment.fence(db, self.replacement, state)
            for change in ("task", "work_key", "follows", "component"):
                other = json.loads(json.dumps(state))
                if change == "work_key":
                    other["attempts"][-1]["work_key"] = ["SWE", "SYN-999"]
                else:
                    other["delivery"][change] = "SYN-999"
                with self.subTest(change=change), self.assertRaises(delivery.Hold):
                    containment.fence(db, self.replacement, other)

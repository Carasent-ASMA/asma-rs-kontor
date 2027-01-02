"""Run a trusted desk poll against isolated records, a real branch and a bare remote."""
import copy
import fcntl
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

SOURCE = Path(__file__).resolve().parents[2] / "workflow/skills/pr-review/scripts/draft_recovery.py"
sys.path.insert(0, str(SOURCE.parents[2] / "epic-orchestration/scripts"))
from kontor_fleet import guidance  # noqa: E402

rules = runpy.run_path(str(SOURCE))
advance, digest = rules["advance"], rules["digest"]
REPO = "example/library"
PROJECT = dict(key="sample", forge=dict(organization="example", repositories=[REPO], base_branch="main"))


def snapshot(number=7, branch="fix/feature", head="a" * 40):
    subject = dict(repo=REPO, number=number, author="author", head_sha=head,
                   base_sha="b" * 40, target_sha="c" * 40)
    return dict(
        mode="owner", queued=0, dependencies=digest("requirements"),
        item=dict(subject, branch=branch, base_branch="main", fork=False, is_draft=True),
        controls=dict(subject, controls=dict(human=False, hold=False), paused=False,
                      complete=True, source_digest=digest("controls")),
        rows={f"library#{number}": dict(owner="desk host", draft=True, draft_check="verify",
                 assessment=digest(subject), operation=digest("poll"),
                 head=head, base=subject["base_sha"], target_sha=subject["target_sha"])})


class Host:
    def __init__(self):
        self.current = snapshot()
        self.authority = dict(grant=digest("scope"), route=digest("route"),
                              owner="writer", workspace="room", writer="vacant", prior="clear")
        self.verdict = "useful"
        self.saved = {}
        self.observe = Mock(side_effect=lambda repo, number: self.observation())
        self.discover = Mock(side_effect=lambda state, items: self.current["rows"])
        self.assess = Mock(side_effect=lambda c: dict(subject=digest(c), verdict=self.verdict,
                                                     evidence=digest("assessment proof")))
        self.qualify = Mock(side_effect=lambda r: dict(subject=digest(r), **self.authority))
        self.submit = Mock()
        self.readback = Mock(return_value=None)

    def observation(self):
        return {k: v for k, v in self.current.items() if k != "rows"}

    def save(self, state):
        self.saved = json.loads(json.dumps(state))

    def poll(self):
        return advance(self, copy.deepcopy(self.saved), PROJECT, REPO, self.current["item"]["number"])


class DraftTests(unittest.TestCase):
    def setUp(self):
        self.host = Host()

    def test_assessment_survives_threshold_and_dependency_change_invalidates_it(self):
        h = self.host
        h.current["rows"]["library#7"].update(draft_check="assess", operation=digest("earlier poll"))
        self.assertEqual(h.poll(), "await takeover window")
        h.current["rows"]["library#7"].update(draft_check="verify", operation=digest("next poll"))
        self.assertEqual(h.poll(), "reconcile prior effect")
        self.assertEqual(h.assess.call_count, 1)
        self.assertEqual(h.submit.call_count, 1)
        for verdict in ("waiting", "not useful", "unsure"):
            h = Host()
            h.verdict = verdict
            self.assertEqual(h.poll(), verdict)
            self.assertEqual(h.poll(), verdict)
            self.assertEqual(h.assess.call_count, 1)
            h.submit.assert_not_called()
            h.current["dependencies"] = digest("dependency delivered")
            h.verdict = "useful"
            h.poll()
            self.assertEqual(h.assess.call_count, 2)
            self.assertEqual(h.submit.call_count, 1)

    def test_stale_or_ineligible(self):
        for part, changes in [
            ("item", dict(fork=True)), ("item", dict(is_draft=1)), ("item", dict(branch="main")),
            ("item", dict(author="other")), ("item", dict(number=True)),
            ("controls", dict(complete=False)), ("controls", dict(paused=True)),
            ("controls", dict(controls=dict(hold=False, human=True))),
            ("controls", dict(controls=dict(hold=True, human=False))),
            ("controls", dict(controls=None)), ("controls", dict(target_sha="d" * 40)),
            ("row", dict(owner="existing writer")), ("row", dict(head="d" * 40)),
            ("row", dict(draft_check=None)), ("row", dict(operation="missing")),
            ("row", dict(base="d" * 40)), ("row", dict(target_sha="d" * 40)),
            (None, dict(mode="review")), (None, dict(queued=1)), (None, dict(queued=False)),
            (None, dict(dependencies=None)),
        ]:
            with self.subTest(part=part, changes=changes):
                h = Host()
                if part == "row":
                    h.current["rows"]["library#7"].update(changes)
                else:
                    (h.current[part] if part else h.current).update(changes)
                advance(h, {}, PROJECT, REPO, 7)
                h.submit.assert_not_called()
        for k, v in (("repo", "example/else"), ("number", True), ("number", -2)):
            with self.assertRaises(ValueError):
                advance(self.host, {}, PROJECT, **dict({"repo": REPO, "number": 7}, **{k: v}))
        self.host.observe.assert_not_called()

    def test_no_authority_from_discovery_or_assessment(self):
        for overrides in (dict(grant=True), dict(owner=""), dict(route=None), dict(workspace=None),
                          dict(writer="unknown"), dict(prior="uncertain")):
            h = Host()
            h.authority.update(overrides)
            self.assertEqual(h.poll(), "recheck authority and prior effects")
            h.submit.assert_not_called()
        h = self.host
        h.assess.side_effect = None
        h.assess.return_value = dict(verdict="useful", evidence=digest("other"), subject=digest("old"))
        self.assertEqual(h.poll(), "obtain scoped usefulness evidence")
        h.assess.side_effect = Host().assess
        h.qualify.side_effect = None
        h.qualify.return_value = dict(h.authority, subject=digest("another PR"))
        self.assertEqual(h.poll(), "recheck authority and prior effects")
        h.submit.assert_not_called()

    def test_recheck_under_lock_and_failure_to_save(self):
        h = self.host
        h.observe.side_effect = [h.observation(), dict(h.observation(), queued=False)]
        self.assertEqual(h.poll(), "refresh changed evidence")
        h.submit.assert_not_called()
        h = Host()
        calls = iter(("old", "new"))
        h.qualify.side_effect = lambda r: dict(h.authority, subject=digest(r), grant=digest(next(calls)))
        self.assertEqual(h.poll(), "refresh changed evidence")
        h.submit.assert_not_called()
        h = Host()
        h.save = Mock(side_effect=[None, OSError("storage unavailable")])
        with self.assertRaises(OSError):
            h.poll()
        h.submit.assert_not_called()

    def test_lost_reply_head_change_and_terminal_negative(self):
        h = self.host
        h.submit.side_effect = TimeoutError
        with self.assertRaises(TimeoutError):
            h.poll()
        claim = h.submit.call_args.args[0]
        h.current = snapshot(head="d" * 40)
        h.current["controls"]["controls"]["human"] = True
        h.readback.side_effect = OSError("transient readback failure")
        self.assertEqual(h.poll(), "reconcile prior effect")
        h.readback.side_effect = None
        receipt = dict(operation=claim["operation"], evidence=digest("witness"),
                       status="fenced_absent", writer_closed=True)
        for result in (None, dict(receipt, status="missing"), dict(receipt, writer_closed=False),
                       dict(receipt, operation=digest("different")), dict(receipt, evidence=None)):
            h.readback.return_value = result
            self.assertEqual(h.poll(), "reconcile prior effect")
        self.assertEqual(h.observe.call_count, 2)
        h.readback.return_value = receipt
        self.assertEqual(h.poll(), "recheck eligible route")
        self.assertEqual(h.poll(), "author control")
        h.current = snapshot()
        h.current["controls"]["source_digest"] = digest("same comments, different order")
        self.assertEqual(h.poll(), "await changed route")
        self.assertEqual(h.assess.call_count, 1)
        self.assertEqual(h.submit.call_count, 1)
        h.authority.update(route=digest("eligible successor"))
        h.submit.side_effect = None
        h.poll()
        self.assertEqual(h.submit.call_count, 2)
        self.assertNotEqual(h.submit.call_args.args[0]["operation"], claim["operation"])

    def test_branch_and_workspace_collisions_across_prs(self):
        h = self.host
        h.poll()
        h.current = snapshot(9)
        self.assertEqual(h.poll(), "existing branch writer")
        h.current = snapshot(9, "fix/another")
        self.assertEqual(h.poll(), "existing workspace writer")
        self.assertEqual(h.submit.call_count, 1)

    def test_corrupt_receipt_never_releases_writer(self):
        h = self.host
        h.poll()
        key = f"{REPO}#7"
        work = h.saved["draft_recovery"][key]["work"][0]
        for receipt in (None, {}, dict(status="unknown"), dict(status="verified", writer_closed=True),
                        dict(status="fenced_absent", writer_closed=True, operation=digest("other"),
                             evidence=digest("proof"))):
            work["receipt"] = receipt
            self.assertIn(key, rules["outstanding"](h.saved))
            self.assertEqual(h.poll(), "reconcile prior effect")
            h.current = snapshot(9)
            self.assertEqual(h.poll(), "existing branch writer")
            h.current = snapshot()
        work["claim"]["candidate"]["branch"] = "other"
        with self.assertRaises(ValueError):
            h.poll()
        self.assertEqual(h.submit.call_count, 1)

    def test_verified_writer_receipt_requires_writer_attribution(self):
        h = self.host
        h.poll()
        claim = h.submit.call_args.args[0]
        key = f"{REPO}#7"
        base = dict(operation=claim["operation"], status="verified", writer_closed=True,
                    head="e" * 40, evidence=digest("independent proof"))
        recover = rules["reconcile_writers"]
        for vendors in (None, [], "", "writer", ["first", ""], [" "], ["first", None], [3]):
            with self.subTest(vendors=vendors):
                receipt = dict(base) if vendors is None else dict(base, writer_vendors=vendors)
                h.readback.return_value = receipt
                self.assertEqual(recover(h.saved, PROJECT, h.readback, h.save),
                                 {key: "verify resulting work"})
                self.assertIn(key, rules["outstanding"](h.saved))
                self.assertFalse(rules["review_handoffs"](h.saved))
                self.assertEqual(h.poll(), "verify resulting work")
                self.assertIn(key, rules["outstanding"](h.saved))
        receipt = dict(base, writer_vendors=["writer"])
        h.readback.return_value = receipt
        self.assertEqual(recover(h.saved, PROJECT, h.readback, h.save),
                         {key: "continue independent review"})
        handoff = rules["review_handoffs"](h.saved)[claim["operation"]]
        self.assertEqual(handoff["writer_vendors"], ["writer"])
        self.assertEqual(h.submit.call_count, 1)

    def test_canonical_pr_identity_and_invalid_cached_verdict(self):
        h = self.host
        h.current["rows"] = snapshot(9)["rows"]
        self.assertEqual(h.poll(), "recheck draft and ownership")
        h.current = snapshot()
        h.current["mode"] = "review"
        h.poll()
        cached, = h.saved["draft_recovery"][f"{REPO}#7"]["verdicts"].values()
        cached["candidate"]["number"] = 9
        h.current["mode"] = "owner"
        h.verdict = "waiting"
        self.assertEqual(h.poll(), "waiting")
        h.submit.assert_not_called()

    def test_shared_mutable_host_reads_cannot_conceal_a_stop(self):
        h = self.host

        def observe(repo, number):
            if h.observe.call_count > 1:
                h.current["controls"]["controls"]["human"] = True
            return h.observation()

        h.observe.side_effect = observe
        self.assertEqual(h.poll(), "refresh changed evidence")
        h.submit.assert_not_called()

        h = Host()

        def qualify(request):
            h.authority["subject"] = digest(request)
            if h.qualify.call_count > 1:
                h.authority["writer"] = "busy"
            return h.authority

        h.qualify.side_effect = qualify
        self.assertEqual(h.poll(), "refresh changed evidence")
        h.submit.assert_not_called()

    def test_rebuild_discovery_without_cached_or_changed_rows(self):
        h = self.host
        h.observe.side_effect = lambda repo, n: h.current
        self.assertEqual(h.poll(), "recheck draft and ownership")
        h.submit.assert_not_called()
        h = Host()
        h.discover.side_effect = [snapshot()["rows"], {}]
        self.assertEqual(h.poll(), "refresh changed evidence")
        self.assertEqual(h.discover.call_count, 2)
        self.assertEqual(h.discover.call_args.args[1], [h.current["item"]])
        h.submit.assert_not_called()

    def test_recover_missing_writer_without_discovery_or_a_second_submit(self):
        h = self.host
        h.submit.side_effect = TimeoutError
        with self.assertRaises(TimeoutError):
            h.poll()
        claim = h.submit.call_args.args[0]
        record = dict(operation=claim["operation"], status="verified", writer_closed=True,
                      head="e" * 40, evidence=digest("independent proof"),
                      writer_vendors=["first", "other", "first"])
        recover = rules["reconcile_writers"]
        key = f"{REPO}#7"
        stopped = dict(PROJECT, key="elsewhere")
        self.assertEqual(recover(h.saved, stopped, h.readback, h.save), {key: "recheck project"})
        h.readback.assert_not_called()
        for issue, expected in [(TimeoutError(), "reconcile prior effect"),
                                (None, "reconcile prior effect"),
                                (dict(record, operation=digest("stale")), "verify resulting work")]:
            read = Mock(side_effect=[issue])
            self.assertEqual(recover(h.saved, PROJECT, read, h.save), {key: expected})
            self.assertIn(key, rules["outstanding"](h.saved))
        h.readback.return_value = record
        with self.assertRaises(OSError):
            recover(copy.deepcopy(h.saved), PROJECT, h.readback, Mock(side_effect=OSError()))
        self.assertIn(key, rules["outstanding"](h.saved))
        self.assertEqual(recover(copy.deepcopy(h.saved), PROJECT, h.readback, h.save),
                         {key: "continue independent review"})
        self.assertEqual(recover(h.saved, PROJECT, h.readback, h.save), {})
        row = rules["review_handoffs"](h.saved)[claim["operation"]]
        self.assertEqual(row["writer_vendors"], ["first", "other"])
        self.assertEqual(row["grant"], claim["grant"])
        self.assertEqual(row["original"], claim["candidate"]["head_sha"])
        self.assertEqual(h.submit.call_count, 1)

    def test_handoff_survives_exit_after_save_and_a_reset_draft_clock(self):
        h = self.host
        h.poll()
        claim = h.submit.call_args.args[0]
        self.assertFalse(rules["review_handoffs"](h.saved))
        h.readback.return_value = dict(operation=claim["operation"], writer_closed=True,
                                       status="verified", head="d" * 40, evidence=digest("verified"),
                                       writer_vendors=["writer"])
        save = h.save

        def interrupted(state):
            save(state)
            raise InterruptedError

        h.save = interrupted
        with self.assertRaises(InterruptedError):
            h.poll()
        restarted = Host()
        restarted.saved = copy.deepcopy(h.saved)
        restarted.current = snapshot(head="d" * 40)
        restarted.current["rows"] = {}
        self.assertFalse(rules["outstanding"](restarted.saved))
        for _ in range(2):
            restarted.poll()
            handoffs = rules["review_handoffs"](restarted.saved)
            self.assertEqual(list(handoffs), [claim["operation"]])
            self.assertEqual(handoffs[claim["operation"]]["head"], "d" * 40)
            self.assertEqual(handoffs[claim["operation"]]["writer_vendors"], ["writer"])
        restarted.submit.assert_not_called()

    def test_fresh_process_after_lost_reply_keeps_original_work(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def git(*args):
                return subprocess.check_output(["git", "-C", str(root), *args], text=True).strip()

            git("init", "-q", "-b", "fix/feature")
            git("config", "user.name", "Fixture")
            git("config", "user.email", "test@example.invalid")
            git("config", "commit.gpgSign", "false")
            git("init", "--bare", "-q", "origin.git")
            work = root / "work"
            work.write_text("original\n")
            git("add", "work")
            git("commit", "-qm", "Original")
            base = git("rev-parse", "HEAD")
            git("push", "-q", "./origin.git", "HEAD")
            lock, disk = root / "lock", root / "state"

            def save(state):
                disk.write_text(json.dumps(state))

            def deliver(claim):
                # The second poll cannot enter before the first records intent.
                with (root / "deliveries").open("a") as f:
                    f.write(claim["operation"] + "\n")
                work.write_text(work.read_text() + "resumed\n")
                git("commit", "-qm", "Continue", "--", "work")
                git("push", "-q", "./origin.git", "HEAD")
                os._exit(17)

            def run(host):
                with lock.open("a") as handle:
                    fcntl.flock(handle, fcntl.LOCK_EX)
                    host.save = save
                    host.current = snapshot(head=base)
                    state = json.loads(disk.read_text()) if disk.exists() else {}
                    return advance(host, state, PROJECT, REPO, 7)

            children = []
            for _ in range(2):
                pid = os.fork()
                if pid == 0:
                    try:
                        self.host.submit = deliver
                        run(self.host)
                    except BaseException:
                        os._exit(70)
                    os._exit(0)
                children.append(pid)
            codes = [os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) for pid in children]
            self.assertEqual(sorted(codes), [0, 17])
            operation, = (root / "deliveries").read_text().splitlines()
            tip = git("--git-dir=origin.git", "rev-parse", "refs/heads/fix/feature")
            self.assertEqual(git("--git-dir=origin.git", "rev-parse", tip + "^"), base)
            self.assertEqual(git("--git-dir=origin.git", "show", tip + ":work"), "original\nresumed")
            proof = dict(operation=operation, status="verified", head=tip,
                         writer_closed=True, evidence=digest([base, tip]),
                         writer_vendors=["writer"])
            h = self.host
            h.readback.return_value = dict(proof, head=base)
            self.assertEqual(run(h), "verify resulting work")
            h.readback.return_value = proof
            self.assertEqual(run(h), "continue independent review")
            self.assertEqual(run(h), "continue independent review")
            h.submit.assert_not_called()


class AssessmentTests(unittest.TestCase):
    def setUp(self):
        self.h = Host()
        self.sources = {k: digest(k) for k in ("ticket", "diff", "need", "dependencies")}
        self.h.current["dependencies"] = digest(self.sources)
        self.current = self.h.current
        self.state = {}
        self.route = digest("authorized read-only route")

    def poll(self, route=None):
        return rules["assess"](self.state, PROJECT, REPO, 7, self.current, self.sources, route=route)

    def result(self, request, **changes):
        receipt = dict(operation=request["operation"], route=self.route, subject=request["subject"],
                       status="verified", evidence=digest("verified response"), verdict="useful")
        return rules["record_assessment"](self.state, PROJECT, REPO, 7, lambda r: dict(receipt, **changes))

    def test_independent_direct_result_is_bound_to_original_turn_after_restart(self):
        request = self.poll(self.route)
        reader = self.state["draft_recovery"][f"{REPO}#7"]["reader"]
        operation = request["operation"]
        goal, assignment, prompt = f"draft-{operation}", digest("assignment"), digest("prompt")
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"XDG_STATE_HOME": tmp}):
            root = Path(tmp).resolve()
            (root / "orchestration").mkdir()
            (root / "orchestration/orchestration.yml").write_text(
                "schema_version: 1\nproject:\n  key: sample\n  resource_roots: {a: example/library}\n")
            project, _ = guidance._config(root)
            read = rules["direct_assessment"]
            self.assertIsNone(read(root, root, reader))
            self.assertFalse((root / "kontor").exists())
            answer = json.dumps(dict(subject=reader["subject"], verdict="waiting",
                                     findings=["dependency remains"], limits="read only"))
            data = dict(subject=reader["subject"], operation=operation, route=self.route,
                        agent_id="native", input_id="input", turn_id="turn", result=answer)
            packet = dict(assignment_id=assignment, outcome="verified", executor="reader", verifier="qa")
            evidence = root / f"{operation}.json"
            evidence.write_text(json.dumps(dict(packet, evidence=data)))
            result = root / "result.json"
            result.write_text(json.dumps(dict(packet, evidence_path=str(evidence))))
            proof = dict(goal_id=goal, scope="scope", assignment_id=assignment,
                         input_sha256=prompt, input_id="input", turn_id="turn",
                         reviewer=dict(native_id="native"), result_sha256=hashlib.sha256(answer.encode()).hexdigest())
            proof["return_readback_sha256"] = digest(proof)
            job = dict(scope="scope", phase="accepted", revision=1, reply_proof=proof)
            with guidance._history(project) as db:
                db.execute("INSERT INTO pins(assignment_id,goal_id,prompt_hash) VALUES (?,?,?)",
                           (assignment, goal, prompt))
                db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
                db.execute("INSERT INTO dispatch VALUES (?,1,?)", (goal, json.dumps(job)))
            self.assertIsNone(read(root, root, reader))
            verified = guidance.record(root, result)
            receipt = read(root, root, reader)
            self.assertEqual(receipt["evidence"], verified["evidence_hash"])
            self.assertEqual(receipt["verdict"], "waiting")
            for key in ("turn_id", "input_id", "assignment_id", "result_sha256", "goal_id"):
                other = dict(proof, **{key: "other"})
                other.pop("return_readback_sha256")
                other["return_readback_sha256"] = digest(other)
                with guidance._history(project) as db:
                    db.execute("UPDATE dispatch SET body=?", (json.dumps(dict(job, reply_proof=other)),))
                self.assertIsNone(read(root, root, reader))
            with guidance._history(project) as db:
                db.execute("UPDATE dispatch SET body=?", (json.dumps(job),))
            evidence.write_text(evidence.read_text() + " ")
            self.assertIsNone(read(root, root, reader))
            evidence.write_text(json.dumps(dict(packet, evidence=data)))
            self.assertEqual(read(root, root, reader), receipt)
            with guidance._history(project) as db:
                db.execute("INSERT INTO reassessments VALUES (1, ?, ?, 'new', 'other', 'later')",
                           (assignment, receipt["evidence"]))
            self.assertIsNone(read(root, root, reader))
            self.assertEqual(self.poll(self.route), dict(request, action="reconcile"))

    def test_failed_direct_result_becomes_rejected_receipt_and_releases_reader(self):
        self.poll(self.route)
        journal = self.state["draft_recovery"][f"{REPO}#7"]
        reader = journal["reader"]
        operation = reader["operation"]
        goal, assignment, prompt = f"draft-{operation}", digest("assignment"), digest("prompt")
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"XDG_STATE_HOME": tmp}):
            root = Path(tmp).resolve()
            (root / "orchestration").mkdir()
            config_path = root / "orchestration/orchestration.yml"
            original_config = "schema_version: 1\nproject:\n  key: sample\n  resource_roots: {a: example/library}\n"
            config_path.write_text(original_config)
            project, _ = guidance._config(root)
            read = rules["direct_assessment"]
            answer = "independent check failed: missing limits"
            data = dict(subject=reader["subject"], operation=operation, route=self.route,
                        agent_id="native", input_id="input", turn_id="turn", result=answer)
            packet = dict(assignment_id=assignment, outcome="failed", executor="reader", verifier="qa")
            evidence = root / f"{operation}.json"
            evidence.write_text(json.dumps(dict(packet, evidence=data)))
            result = root / "result.json"
            result.write_text(json.dumps(dict(packet, evidence_path=str(evidence))))
            proof = dict(goal_id=goal, scope="scope", assignment_id=assignment,
                         input_sha256=prompt, input_id="input", turn_id="turn",
                         reviewer=dict(native_id="native"),
                         result_sha256=hashlib.sha256(answer.encode()).hexdigest())
            proof["return_readback_sha256"] = digest(proof)
            job = dict(scope="scope", phase="accepted", revision=1, reply_proof=proof)
            with guidance._history(project) as db:
                db.execute("INSERT INTO pins(assignment_id,goal_id,prompt_hash) VALUES (?,?,?)",
                           (assignment, goal, prompt))
                db.execute("CREATE TABLE dispatch (goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
                db.execute("INSERT INTO dispatch VALUES (?,1,?)", (goal, json.dumps(job)))
            self.assertIsNone(read(root, root, reader))
            recorded = guidance.record(root, result)
            receipt = read(root, root, reader)
            self.assertEqual(receipt, dict(
                operation=operation, subject=reader["subject"], route=self.route,
                status="rejected", evidence=recorded["evidence_hash"], verdict=None))
            for field in ("operation", "route", "subject"):
                with self.subTest(field=field):
                    self.assertIsNone(read(root, root, dict(reader, **{field: digest("other")})))
            config_path.write_text(original_config.replace("key: sample", "key: other"))
            self.assertIsNone(read(root, root, reader))
            config_path.write_text(original_config)
            self.assertEqual(read(root, root, reader), receipt)
            self.assertEqual(
                rules["record_assessment"](self.state, PROJECT, REPO, 7, lambda r: receipt),
                "refresh assessment evidence")
            self.assertNotIn("reader", journal)
            self.assertIn(reader["subject"], journal["rejected_readers"])
            self.assertEqual(self.poll(self.route)["action"], "refresh assessment evidence")

    def test_sweep_recovers_omitted_draft_once_and_keeps_unknown_send(self):
        first = self.poll(self.route)
        other = snapshot(number=8, branch="feat/other")
        other["dependencies"] = digest(self.sources)
        second = rules["assess"](self.state, PROJECT, REPO, 8, other, self.sources, route=self.route)
        self.h.save(self.state)
        # Neither PR is in discovery. The first response was lost during restart.
        def readback(reader):
            if reader["operation"] == first["operation"]:
                raise TimeoutError
            return dict(operation=second["operation"], route=self.route, subject=second["subject"],
                        status="rejected", evidence=digest("scope check failed"))

        sweep = rules["reconcile_assessments"]
        state = copy.deepcopy(self.h.saved)
        self.assertEqual(sweep(state, PROJECT, readback, self.h.save),
                         {f"{REPO}#7": "reconcile", f"{REPO}#8": "refresh assessment evidence"})
        self.state = copy.deepcopy(self.h.saved)
        self.assertEqual(self.poll(self.route), dict(first, action="reconcile"))
        self.assertEqual(rules["assess"](self.state, PROJECT, REPO, 8, other,
                                         self.sources, route=self.route)["action"],
                         "refresh assessment evidence")
        proof = dict(operation=first["operation"], route=self.route, subject=first["subject"],
                     status="verified", evidence=digest("terminal"), verdict="waiting")
        read = Mock(return_value=proof)
        self.assertEqual(sweep(self.state, PROJECT, read, self.h.save), {f"{REPO}#7": "waiting"})
        self.assertEqual(sweep(copy.deepcopy(self.h.saved), PROJECT, read, self.h.save), {})
        read.assert_called_once()
        self.h.submit.assert_not_called()

    def test_missing_receipt_and_transport_errors_preserve_the_reservation(self):
        self.poll(self.route)
        read, save = Mock(), Mock()
        for problem in (FileNotFoundError(), OSError(), subprocess.TimeoutExpired("status", 1),
                        subprocess.CalledProcessError(1, "status")):
            with self.subTest(problem=problem):
                read.side_effect = problem
                self.assertEqual(rules["reconcile_assessments"](self.state, PROJECT, read, save),
                                 {f"{REPO}#7": "reconcile"})
                self.assertEqual(self.poll(self.route)["action"], "reconcile")
                save.assert_not_called()

    def test_sweep_never_routes_another_project_or_misfiled_assessment(self):
        self.poll(self.route)
        read, save = Mock(), Mock()
        sweep = rules["reconcile_assessments"]
        for p in (dict(PROJECT, key="another"), dict(PROJECT, forge=dict(PROJECT["forge"], repositories=[]))):
            self.assertEqual(sweep(self.state, p, read, save), {f"{REPO}#7": "recheck project"})
        book = self.state["draft_recovery"]
        book[f"{REPO}#9"] = book.pop(f"{REPO}#7")
        with self.assertRaises(ValueError):
            sweep(self.state, PROJECT, read, save)
        read.assert_not_called()
        save.assert_not_called()

    def test_sweep_never_treats_a_save_failure_as_a_missing_receipt(self):
        first = self.poll(self.route)
        read = Mock(return_value=dict(operation=first["operation"], route=self.route,
                                      subject=first["subject"], status="fenced_absent",
                                      evidence=digest("fenced")))
        with self.assertRaises(OSError):
            rules["reconcile_assessments"](copy.deepcopy(self.state), PROJECT, read,
                                           Mock(side_effect=OSError("disk unavailable")))
        self.assertEqual(self.poll(self.route)["action"], "reconcile")

    def test_rechecks_are_stable_across_the_window_and_restarts(self):
        self.current["rows"]["library#7"]["draft_check"] = "assess"
        self.assertEqual(self.poll()["action"], "await reader")
        first = self.poll(self.route)
        self.assertEqual(first["action"], "submit")
        self.state = json.loads(json.dumps(self.state))
        self.current["rows"]["library#7"].update(draft_check="verify", operation=digest("new poll"))
        self.current["controls"]["source_digest"] = digest("fresh")
        check = self.poll(digest("other route"))
        self.assertEqual(check, dict(first, action="reconcile"))
        self.h.saved = copy.deepcopy(self.state)
        self.assertEqual(self.h.poll(), "reconcile read-only assessment")
        self.h.assess.assert_not_called()
        self.h.submit.assert_not_called()
        self.assertEqual(self.result(first), "useful")
        self.assertEqual(self.poll(self.route)["action"], "useful")
        self.h.saved = copy.deepcopy(self.state)
        self.assertEqual(self.h.poll(), "reconcile prior effect")
        self.h.assess.assert_not_called()
        self.h.submit.assert_called_once()
        self.assertEqual(rules["assess"](self.h.saved, PROJECT, REPO, 7,
                                        self.current, self.sources)["action"], "reconcile prior work")

    def test_holds_scope_and_incomplete_inputs_never_reserve(self):
        for field in tuple(self.sources):
            with self.subTest(field=field):
                old = self.sources.pop(field)
                with self.assertRaises(ValueError):
                    self.poll(self.route)
                self.sources[field] = old
        with self.assertRaises(ValueError):
            rules["assess"](self.state, PROJECT, "other/library", 7, self.current, self.sources)
        self.current["controls"]["controls"]["human"] = True
        self.assertEqual(self.poll(self.route)["action"], "author control")
        self.assertEqual(self.state, {})

    def test_nonmatching_evidence_never_releases_pending_reader(self):
        first = self.poll(self.route)
        old = copy.deepcopy(self.state)
        for field, value in [("subject", digest("other")), ("operation", "unknown"),
                             ("route", digest("new")), ("evidence", ""), ("status", "timeout"),
                             ("verdict", "approved")]:
            with self.subTest(field=field):
                self.assertEqual(self.result(first, **{field: value}), "reconcile")
                self.assertEqual(self.state, old)
        self.sources["ticket"] = digest("new scope")
        self.current["dependencies"] = digest(self.sources)
        self.assertEqual(self.poll(self.route)["action"], "reconcile")
        self.assertEqual(self.result(first, verdict="waiting"), "waiting")
        second = self.poll(self.route)
        self.assertEqual(second["action"], "submit")
        self.assertNotEqual(first["subject"], second["subject"])
        self.assertEqual(self.result(first), "reconcile")
        self.assertEqual(self.result(second, verdict="unsure"), "unsure")
        self.assertEqual(self.poll(self.route)["action"], "unsure")

    def test_only_a_confirmed_negative_can_release_a_lost_delivery(self):
        first = self.poll(self.route)
        self.assertEqual(self.result(first, status="fenced_absent", verdict=None), "await changed route")
        self.assertEqual(self.poll(self.route)["action"], "await changed route")
        other = self.poll(digest("alternative"))
        self.assertEqual(other["action"], "submit")
        self.assertNotEqual(first["operation"], other["operation"])

    def test_branch_writer_and_damaged_result_do_not_submit(self):
        other = Host()
        other.current = snapshot(9)
        other.poll()
        self.state = other.saved
        self.assertEqual(self.poll(self.route)["action"], "existing branch writer")
        self.state = {}
        first = self.poll(self.route)
        self.assertEqual(self.result(first, verdict="waiting"), "waiting")
        self.state["draft_recovery"][f"{REPO}#7"]["verdicts"][first["subject"]]["candidate"]["number"] = 8
        self.assertEqual(self.poll(self.route)["action"], "reconcile recorded assessment")
        self.assertNotIn("reader", self.state["draft_recovery"][f"{REPO}#7"])

    def test_damaged_reader_never_resubmits(self):
        self.poll(self.route)
        self.state["draft_recovery"][f"{REPO}#7"]["reader"] = None
        self.h.saved = copy.deepcopy(self.state)
        for call in (lambda: self.poll(self.route), self.h.poll):
            with self.assertRaisesRegex(ValueError, "reservation changed"):
                call()
        self.h.submit.assert_not_called()

    def test_damaged_assessment_cannot_authorize_work(self):
        first = self.poll(self.route)
        self.assertEqual(self.result(first, verdict="waiting"), "waiting")
        original = copy.deepcopy(self.state)
        for field, value in (("verdict", "useful"), ("operation", digest("other")),
                             ("route", None), ("evidence", digest("unrelated"))):
            with self.subTest(field=field):
                self.state = copy.deepcopy(original)
                journal = self.state["draft_recovery"][f"{REPO}#7"]
                journal["verdicts"][first["subject"]][field] = value
                self.assertEqual(self.poll(self.route)["action"], "reconcile recorded assessment")
                self.h.saved = copy.deepcopy(self.state)
                self.h.assess.side_effect = None
                self.h.assess.return_value = None
                self.assertEqual(self.h.poll(), "obtain scoped usefulness evidence")
                self.h.submit.assert_not_called()

    def test_brief_covers_only_the_reserved_evidence_and_exact_decision_scope(self):
        material = {k: k for k in self.sources}
        make = rules["assessment_brief"]
        first = self.poll(self.route)
        brief = make(first, material)
        self.assertIn(first["subject"], brief)
        for field in ("repo", "number", "head_sha", "base_sha", "target_sha"):
            self.assertIn(f'"{field}": {json.dumps(first["candidate"][field])}', brief)
        self.assertNotIn('"author":', brief)
        self.assertIn("which exact action", brief)
        self.assertIn("independent work", brief)
        self.assertIn("No tools", brief)
        self.assertNotIn(self.route, brief)
        for bad in (dict(material, diff="stale"), dict(material, extra="private"), {}):
            with self.assertRaises(ValueError):
                make(first, bad)
        with self.assertRaises(ValueError):
            make(self.poll(self.route), material)
        with self.assertRaises(ValueError):
            make(dict(first, subject=digest("another")), material)

    def test_failed_complete_reply_needs_new_evidence_and_cannot_authorize_a_writer(self):
        first = self.poll(self.route)
        self.assertEqual(self.result(first, status="rejected"), "reconcile")
        self.assertEqual(self.result(first, status="rejected", verdict=None),
                         "refresh assessment evidence")
        self.state = json.loads(json.dumps(self.state))
        for route in (self.route, digest("another")):
            self.assertEqual(self.poll(route)["action"], "refresh assessment evidence")
        self.h.saved = copy.deepcopy(self.state)
        self.assertEqual(self.h.poll(), "refresh assessment evidence")
        self.h.assess.assert_not_called()
        self.h.submit.assert_not_called()
        self.sources["dependencies"] = digest("exact list of dependent changes")
        self.current["dependencies"] = digest(self.sources)
        second = self.poll(self.route)
        self.assertEqual(second["action"], "submit")
        self.assertNotEqual(second["subject"], first["subject"])
        self.assertEqual(self.result(first), "reconcile")
        self.assertEqual(self.result(second), "useful")
        self.assertEqual(self.poll(self.route)["action"], "useful")
        self.assertEqual(self.h.submit.call_count, 0)

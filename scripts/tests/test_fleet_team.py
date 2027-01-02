"""Single publication, actual dispatch, independent review, and inherited stops."""

import json
import os
import unittest
import uuid
from unittest.mock import Mock, patch

import test_fleet_lifecycle as fixture
from kontor_fleet import delivery, delegation, lifecycle, team, supervision

BUILDER = "team/example/implement"


def _finished_rows():
    """Three ended commands as one real tester left them. The failed one has a late notice."""
    from test_fleet_intermediate_tools import failure, success

    lookup = failure()
    late = dict(type="tool_call", name="task_notification", callId="task_notification_late", status="failed",
                error=dict(message="lookup"), detail=dict(type="plain_text", label="lookup", text="lookup"),
                metadata=dict(synthetic=True, source="claude_task_notification", taskId="late",
                              toolUseId=lookup["callId"], status="failed"))
    piped = dict(success(), callId="toolu_piped",
                 detail=dict(type="shell", command="$PY -m unittest 2>&1 | head", output="OK"))
    return [lookup, piped, late, success()]


class Team(unittest.TestCase):
    def setUp(self):
        suite = self.suite = fixture.LifecycleTests()
        suite.setUp()
        self.addCleanup(suite.doCleanups)
        self.case, self.h, self.terms = suite.case, suite.h, suite.terms
        suite.goal.unlink()  # The fixture normally installs a writer-only envelope.
        # The delivery fixture also created an unclaimed single-order grant.
        (self.single,) = delivery._folder().glob("?" * 64 + ".json")
        self.saved = self.single.rename(self.h.root / "prior-order.json")
        self.terms["grant"] = self.h.world.grant = "c" * 64
        self.watch = Mock()
        self.watch._selected.return_value = self.h.root
        self.watch.registration.return_value = self.h.world.grant

    def publish(self, **options):
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            return team.publish(
                self.watch, self.terms, authorization="a" * 64, **options
            )

    def inspect(self):
        return team.inspect(self.h.root, "SYN-1", "SYN-2", self.watch)

    def test_one_decision_for_builder_qa_and_audit(self):
        key = self.publish()
        self.assertEqual(key, self.publish())
        self.assertEqual(key, self.suite.goal.stem)
        self.assertEqual(
            self.inspect()["bindings"],
            {"SWE": BUILDER, "QA": fixture.QA, "AUD": fixture.AUD},
        )
        old = self.suite.goal.read_bytes()
        place = json.loads(self.case.place.read_text())
        place.pop("delivery_id")
        self.case.place.write_text(json.dumps(place))
        state = self.case.start()
        self.assertEqual(state["delivery"]["id"], key)
        worker = self.case.worker
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            receipt = delegation.accept(self.h.root, self.case.root, self.watch)
            self.assertEqual(receipt["role"], "SWE")
            self.assertEqual(receipt["parent"], self.terms["owner"])
            self.assertEqual(receipt["remaining"], {"financial": 80, "compute": 900})
        self.assertIn(
            "accept --goal=" + self.case.root, json.dumps(self.h.world.agents[worker])
        )
        self.suite.settle(self.case.root, 0)
        agents = [worker]
        for role in ("QA", "AUD"):
            reviewer, _ = self.suite.verify(role, "pass")
            agents.append(reviewer)
        self.assertEqual(len(set(agents)), 3)
        self.assertEqual(self.inspect()["remaining"], {"financial": 60, "compute": 700})
        self.assertEqual(self.case.charges(), 3)
        self.assertEqual(self.suite.goal.read_bytes(), old)

    def test_writer_accepts_only_the_pinned_split_catalog(self):
        h = self.h
        repo = h.workspace.rename(h.root / "catalog-source")
        h.git_at(repo, "worktree", "add", "-qb", "catalog", str(h.workspace))
        h.world.cwd = h.workspace
        bundle = h.root / "split-bundle"
        digest, directive = fixture.leases.fixture.write_swe_bundle(
            bundle,
            cwd=h.cwd,
            commit=h.original_commit,
            workspace=h.workspace,
            workspace_commit=h.workspace_commit,
        )
        self.case.job = h.write_assignment(
            self.case.root,
            "SWE",
            "implementation",
            "consequential",
            "SWE • SYN-2 • Work\n" + directive,
        )
        self.case.place = h.write_placement(
            self.case.root,
            commit=h.original_commit,
            bundle=bundle,
            digest=digest,
            expires=self.case.hard,
        )
        self.publish()
        self.case.start()
        with patch.dict(os.environ, PASEO_AGENT_ID=self.case.worker):
            self.assertEqual(
                delegation.accept(h.root, self.case.root, self.watch)["role"], "SWE"
            )
            h.world.cwd = repo
            h.world.write()
            with self.assertRaises(ValueError):
                delegation.accept(h.root, self.case.root, self.watch)

    def test_replacement_after_lost_readiness_keeps_prompt_and_charge(self):
        from kontor_fleet import dispatch

        key = self.publish()
        _, job, placement = self.case.prepare_correction(retired=True)
        original = dispatch._start

        def interrupted(*args, **kwargs):
            original(*args, **kwargs)
            self.h.world.process_requests()
            raise RuntimeError("lost after readiness")

        with patch.object(dispatch, "_start", side_effect=interrupted):
            with self.assertRaisesRegex(RuntimeError, "lost after readiness"):
                self.h.deliver(job, placement)
        before = self.h.state("fix")
        self.assertEqual(self.h.deliver(job, placement)["status"], "accepted")
        self.h.world.process_requests()
        after = self.h.state("fix")
        self.assertEqual(
            before["attempts"][-1]["prompt_hash"], after["attempts"][-1]["prompt_hash"]
        )
        self.assertEqual(after["delivery"]["id"], key)
        worker = after["attempts"][-1]["agent_id"]
        self.assertNotEqual(worker, self.case.worker)
        self.assertIn("accept --goal=fix", json.dumps(self.h.world.agents[worker]))
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            self.assertEqual(
                delegation.accept(self.h.root, "fix", self.watch)["executor"], worker
            )
        self.assertEqual(self.case.charges(), 2)

    def test_no_publication_from_lead_or_invalid_grant(self):
        with self.assertRaisesRegex(ValueError, "operator_required"):
            team.publish(self.watch, self.terms, authorization="b" * 64)
        self.watch.registration.side_effect = lambda pin, b: (
            None if b == fixture.QA else self.h.world.grant
        )
        with self.assertRaisesRegex(ValueError, "missing_authority"):
            self.publish()
        self.assertFalse(self.suite.goal.exists())

    def test_original_owner_and_approval_are_immutable(self):
        self.publish()
        before = self.suite.goal.read_bytes()
        with patch.dict(os.environ, PASEO_AGENT_ID="a-different-lead"):
            with self.assertRaises(ValueError):
                self.inspect()
        with patch.object(supervision, "parent_identity", return_value="f" * 64):
            with self.assertRaises(ValueError):
                self.inspect()
            with self.assertRaises(ValueError):
                self.case.start()
        self.terms["replacement"] = not self.terms["replacement"]
        with self.assertRaisesRegex(ValueError, "goal_changed"):
            self.publish()
        self.assertFalse(self.h.world.agents)
        self.assertEqual(self.suite.goal.read_bytes(), before)

    def test_preserve_stop_and_refuse_republication(self):
        key = self.publish()
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID")
            lifecycle.set_status(key, "revoked")
        for action in (self.inspect, self.publish, self.case.start):
            with self.assertRaisesRegex(ValueError, "revoked"):
                action()

    def test_no_replacement_of_historical_orders(self):
        self.publish()
        self.case.start()
        self.suite.goal.unlink()
        with self.assertRaises(ValueError):
            self.publish()
        self.assertFalse(self.suite.goal.exists())
        self.assertEqual(self.case.charges(), 1)

    def test_concurrent_publication_cannot_charge_the_same_task_twice(self):
        history = team.guidance._history
        before = set(delivery._folder().iterdir())
        entries = []

        def overlap(*args, **kwargs):
            if not entries:
                entries.append("competing")
                team.publish(
                    self.watch, dict(self.terms, epic="SYN-50"), authorization="1" * 64
                )
            return history(*args, **kwargs)

        with patch.object(team.guidance, "_history", side_effect=overlap):
            with self.assertRaisesRegex(ValueError, "overlapping_goals"):
                self.publish()
        self.assertFalse(self.suite.goal.exists())
        key = delivery.goal_id(self.terms["project"], "SYN-50")
        self.assertEqual(
            set(delivery._folder().iterdir()) - before,
            {delivery._folder() / (key + ".json")},
        )

    def test_never_shadow_a_single_order(self):
        self.saved.rename(self.single)
        with self.assertRaisesRegex(ValueError, "overlapping_goals"):
            self.publish()
        self.assertFalse(self.suite.goal.exists())

    def test_never_shadow_paused_planned_work(self):
        task = dict(
            self.terms["tasks"]["SYN-2"], review_sha256="b" * 64, brief_hash="c" * 64
        )
        other = dict(self.terms, epic="SYN-50", tasks={"SYN-3": task})
        key = delivery.goal_id(other["project"], other["epic"], "SYN-3")
        path = self.suite.goal.with_name(key + ".json")
        ext = dict(
            self.suite.extension,
            terms_hash=team.guidance._hash(other),
            planned={"SYN-2": str(self.h.root / "future")},
            repository=str(self.h.cwd),
        )
        path.write_text(json.dumps(dict(terms=other, status="paused", lifecycle=ext)))
        path.chmod(0o600)
        delivery._read(key, envelope=True, publisher_status="paused")
        with self.assertRaisesRegex(ValueError, "overlapping_goals"):
            self.publish()
        self.assertFalse(self.suite.goal.exists())

    def test_never_shadow_a_narrow_same_epic_order(self):
        task = dict(self.terms["tasks"]["SYN-2"], review_sha256="b" * 64)
        other = dict(self.terms, tasks={"SYN-3": task})
        key = delivery.goal_id(other["project"], other["epic"], "SYN-3")
        path = self.suite.goal.with_name(key + ".json")
        path.write_text(json.dumps(dict(terms=other, status="paused")))
        path.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "overlapping_goals"):
            self.publish()
        self.assertFalse(self.suite.goal.exists())

    def test_no_grant_when_ambiguous_expired_or_over_limit(self):
        with patch.object(
            team.watcher,
            "_settings",
            return_value={"roles": {BUILDER: "SWE"}, "watch_bindings": []},
        ):
            with self.assertRaisesRegex(ValueError, "ambiguous_team"):
                self.publish()
        original = self.terms["deadline"]
        self.terms["deadline"] = delivery.stamp(delivery.now())
        with self.assertRaisesRegex(ValueError, "hard_deadline"):
            self.publish()
        self.terms["deadline"] = original
        self.terms["limits"]["financial"] = [10, 10, 1]
        with self.assertRaisesRegex(ValueError, "financial_exhausted"):
            self.publish()
        self.assertFalse(self.suite.goal.exists())

    def test_no_implicit_role_for_older_writer_only_goal(self):
        self.suite.goal.write_text(json.dumps(dict(terms=self.terms, status="active")))
        self.suite.goal.chmod(0o600)
        self.assertEqual(self.inspect()["bindings"], {"SWE": BUILDER})
        with self.assertRaisesRegex(ValueError, "goal_changed"):
            self.publish()

    def _frozen(self):
        h = self.h
        frozen = h.root / "frozen"
        self.publish(initial_qa={"SYN-2": dict(cwd=str(frozen), workspace_id="w2")})
        state = self.case.start()
        h.finish(self.case.worker, "Ready for review")
        commit = h.commit_file("new.txt", "ready")
        h.git_at(h.cwd, "worktree", "add", "-qb", "verify", str(frozen), commit)
        assignment = state["attempts"][-1]["assignment_id"]
        return frozen, commit, assignment

    def _inert(self, worker):
        agent = self.h.world.agents[worker]
        self.h.world.add_entry(
            agent,
            dict(type="reasoning", text="Background search finished."),
            "inert-turn",
        )
        self.h.world.add_entry(
            agent,
            dict(
                type="assistant_message",
                messageId=str(uuid.uuid4()),
                text="Background search finished.",
            ),
            "inert-turn",
            metrics=True,
        )
        self.h.world.write()

    def test_opencode_background_work_needs_a_lead_hint_on_the_same_order(self):
        h = self.h
        policy = h.config / "fleet.yml"
        policy.write_text(policy.read_text().replace(f"{BUILDER}: build", f"{BUILDER}: chain-opencode"))
        self._frozen()
        state = h.state(self.case.root)
        seat = h.world.agents[self.case.worker]
        self.assertEqual(seat["provider"], "opencode")
        h.world.add_entry(seat, dict(type="tool_call", name="bash", status="completed",
                                     callId="wake", error=None), "wake")
        seat["current_turn"] = "wake"
        h.finish(self.case.worker, "The background test completed.")
        with self.assertRaisesRegex(delivery.Hold, "writer_unsettled.*original lead.*hint.*unchanged"):
            team.idle(state, self.terms)
        h.world.add_entry(seat, h.world.peer(self.terms["owner"], "Hint only: confirm the unchanged final commit.",
                                             str(uuid.uuid4())), "hint")
        seat["current_turn"] = "hint"
        h.finish(self.case.worker, "The final commit is unchanged.")
        team.idle(state, self.terms)
        h.world.add_entry(seat, h.world.peer(str(uuid.uuid4()), "Another reply.", str(uuid.uuid4())), "peer")
        seat["current_turn"] = "peer"
        h.finish(self.case.worker, "Done.")
        with self.assertRaises(ValueError) as error:
            team.idle(state, self.terms)
        self.assertNotIn("hint", str(error.exception))

    def test_inert_background_turn_allows_initial_check_and_settlement(self):
        import test_fleet_lead_corrections as native
        from kontor_fleet import dispatch

        h = self.h
        frozen, commit, assignment = self._frozen()
        self._inert(self.case.worker)
        brief = h.root / "brief"
        brief.write_text("QA • SYN-2 • Review the frozen result\nVerify the file.")
        bundle = h.root / "inert-check-bundle"
        bundle.mkdir(mode=0o700)
        (bundle / "links").mkdir(mode=0o700)
        (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
        (bundle / "QA.md").write_text(
            f"Verified QA v1\nCheckout: {frozen}\nCommit: {commit}\nRead links/0001.\n"
        )
        (bundle / "QA.md").chmod(0o600)

        def prepare():
            return lifecycle.cycle(
                h.root,
                "SYN-1",
                "SYN-2",
                "QA",
                brief,
                bundle,
                None,
                pending_writer=assignment,
            )

        (h.cwd / "dirty-before.txt").write_text("dirty\n")
        with self.assertRaises(ValueError):
            prepare()
        (h.cwd / "dirty-before.txt").unlink()
        extra = h.commit_file("extra.txt", "later\n")
        self.assertNotEqual(extra, commit)
        with self.assertRaises(ValueError):
            prepare()
        h.git_at(h.cwd, "reset", "--hard", commit)
        proposal = prepare()
        self.assertEqual(proposal["placement"]["commit"], commit)
        # Only a finished writer is checked, and its last change is still seen.
        writer = h.world.agents[self.case.worker]
        status = writer["status"]
        writer["status"] = "running"
        h.world.write()
        with self.assertRaises(ValueError):
            prepare()
        writer["status"] = status
        h.world.write()
        idle, late = team.idle, h.cwd / "late.txt"

        def changes(*args):
            idle(*args)
            late.write_text("late\n")

        with patch.object(team, "idle", side_effect=changes):
            with self.assertRaises(ValueError):
                prepare()
        late.unlink()
        # A hint of the lead and its answer leave the finished writer ready.
        h.world.add_entry(writer, h.world.peer(self.terms["owner"], "Please name the test.", str(uuid.uuid4())), "hint")
        with self.assertRaises(ValueError):
            h.world.write()
            prepare()
        h.world.add_entry(writer, dict(type="assistant_message", messageId="named", text="test_new"), "hint", metrics=True)
        h.world.write()
        self.assertEqual(prepare()["placement"], proposal["placement"])
        # Paseo unloads the finished writer before its check and settlement.
        h.world.agents[self.case.worker].update(status="closed", attentionReason="finished")
        h.world.write()
        self.assertEqual(prepare()["placement"], proposal["placement"])
        job, place = self.suite.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        listed = dispatch._listed

        def spaces(*args):
            result = listed(*args)
            if args == ("workspace", "ls"):
                result.append(
                    dict(
                        name="ASW • SYN-2 • INITIAL QA",
                        project=native.PROJECT_NAME,
                        workspaceId="w2",
                        isolation="worktree",
                        cwd=str(frozen),
                    )
                )
            return result

        with patch.object(dispatch, "_listed", side_effect=spaces):
            self.assertEqual(
                h.deliver(job, place, binding=fixture.QA, excluded=("red",))["status"],
                "accepted",
            )
            reviewer = h.state(goal)["attempts"][-1]["agent_id"]
            h.world.process_requests()
            with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
                self.assertEqual(
                    delegation.accept(h.root, goal, self.watch)["executor"], reviewer
                )
            self.suite.terminal(job, place, fixture.QA, "pass")
        h.record(
            goal,
            outcome="verified",
            executor=reviewer,
            evidence={
                "revision": commit,
                "role": "QA",
                "verdict": "pass",
                "answer": "PASS",
            },
        )
        self.enterContext(patch.object(team, "_supervisor", return_value=self.watch))
        evidence = dict(
            revision=commit,
            initial_qa_receipt=str(h.root / (goal + ".evidence.json")),
        )

        def settle():
            return h.record(
                self.case.root,
                outcome="verified",
                executor=self.case.worker,
                verifier=reviewer,
                evidence=evidence,
            )[0]

        (h.cwd / "dirty-after.txt").write_text("dirty\n")
        with self.assertRaises(ValueError):
            settle()
        (h.cwd / "dirty-after.txt").unlink()
        later = h.commit_file("later.txt", "later\n")
        self.assertNotEqual(later, commit)
        with self.assertRaises(ValueError):
            settle()
        h.git_at(h.cwd, "reset", "--hard", commit)
        self.assertTrue(settle()["recorded"])
        self.assertEqual(self.case.charges(), 2)

    def test_frozen_initial_check_holds_until_sealed_pass(self):
        import test_fleet_lead_corrections as native
        from kontor_fleet import dispatch

        h = self.h
        frozen, commit, assignment = self._frozen()
        with self.assertRaisesRegex(ValueError, "independent_revision_required"):
            h.record(
                self.case.root,
                outcome="verified",
                executor=self.case.worker,
                evidence={"revision": commit},
            )
        brief = h.root / "brief"
        brief.write_text("QA • SYN-2 • Review the frozen result\nVerify the file.")
        bundle = h.root / "check-bundle"
        bundle.mkdir(mode=0o700)
        (bundle / "links").mkdir(mode=0o700)
        (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
        (bundle / "QA.md").write_text(
            f"Verified QA v1\nCheckout: {frozen}\nCommit: {commit}\nRead links/0001.\n"
        )
        (bundle / "QA.md").chmod(0o600)
        proposal = lifecycle.cycle(
            h.root,
            "SYN-1",
            "SYN-2",
            "QA",
            brief,
            bundle,
            None,
            pending_writer=assignment,
        )
        job, place = self.suite.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        self.assertEqual(proposal["placement"]["cwd"], str(frozen))
        listed = dispatch._listed

        def spaces(*args):
            result = listed(*args)
            if args == ("workspace", "ls"):
                result.append(
                    dict(
                        name="ASW • SYN-2 • INITIAL QA",
                        project=native.PROJECT_NAME,
                        workspaceId="w2",
                        isolation="worktree",
                        cwd=str(frozen),
                    )
                )
            return result

        with patch.object(dispatch, "_listed", side_effect=spaces):
            self.assertEqual(
                h.deliver(job, place, binding=fixture.QA, excluded=("red",))["status"],
                "accepted",
            )
            reviewer = h.state(goal)["attempts"][-1]["agent_id"]
            h.world.process_requests()
            with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
                self.assertEqual(
                    delegation.accept(h.root, goal, self.watch)["executor"], reviewer
                )
            self.suite.terminal(job, place, fixture.QA, "pass")
        h.record(
            goal,
            outcome="verified",
            executor=reviewer,
            evidence={
                "revision": commit,
                "role": "QA",
                "verdict": "pass",
                "answer": "PASS",
            },
        )
        self.enterContext(patch.object(team, "_supervisor", return_value=self.watch))
        evidence = {
            "revision": commit,
            "initial_qa_receipt": str(h.root / (goal + ".evidence.json")),
        }
        with self.assertRaises(ValueError):
            h.record(
                self.case.root,
                outcome="verified",
                executor=self.case.worker,
                evidence=evidence,
            )

        def settle():
            return h.record(
                self.case.root,
                outcome="verified",
                executor=self.case.worker,
                verifier=reviewer,
                evidence=evidence,
            )[0]

        with patch.object(supervision, "parent_identity", return_value="d" * 64):
            with self.assertRaises(ValueError):
                settle()
        self.watch.registration.return_value = None
        with self.assertRaisesRegex(ValueError, "missing_authority"):
            settle()
        self.watch.registration.return_value = self.h.world.grant
        writer = h.world.agents[self.case.worker]
        for changes in ({"status": "running"}, {"backgroundWork": {"runningCount": 1}}):
            with patch.dict(writer, changes):
                h.world.write()
                with self.assertRaises(ValueError):
                    settle()
        h.world.write()
        original = team.guidance._hash

        def changed(value):
            if (
                isinstance(value, dict)
                and value.get("attempts")
                and value["attempts"][-1].get("assignment_id") == assignment
            ):
                return original(dict(value, recovery={"attempts": ["changed"]}))
            return original(value)

        with patch.object(team.guidance, "_hash", side_effect=changed):
            with self.assertRaisesRegex(ValueError, "checkpoint_mismatch"):
                settle()
        self.assertTrue(settle()["recorded"])
        self.watch.registration.return_value = None
        self.assertFalse(settle()["recorded"])
        self.assertEqual(self.case.charges(), 2)

    def _checked(self, verdict="REJECT", *, rows=None, closed=True, unlisted=False):
        """An initial check of an open builder order. It finishes and its chat closes."""
        from test_fleet_intermediate_tools import success
        import test_fleet_lead_corrections as native
        from kontor_fleet import dispatch

        h = self.h
        policy = h.config / "fleet.yml"
        policy.write_text(policy.read_text().replace(
            "check: [[check-model@high], [build-model@high]]", "check: [[claude-model@high]]"))
        frozen, commit, assignment = self._frozen()
        listed = dispatch._listed

        def spaces(*args):
            result = listed(*args)
            if args == ("workspace", "ls"):
                result.append(dict(name="ASW • SYN-2 • INITIAL QA", project=native.PROJECT_NAME,
                                   workspaceId="w2", isolation="worktree", cwd=str(frozen)))
            return result

        self.enterContext(patch.object(dispatch, "_listed", side_effect=spaces))
        proposal = self._propose_check(frozen, commit, assignment)
        job, place = self.suite.files(proposal)
        job, place = job.rename(h.root / "check-job"), place.rename(h.root / "check-place")
        goal = proposal["assignment"]["goal_id"]

        def repeat():
            return h.deliver(job, place, binding=fixture.QA, excluded=("red",))

        self.assertEqual(repeat()["status"], "accepted")
        reviewer = h.state(goal)["attempts"][-1]["agent_id"]
        h.world.process_requests()
        with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
            delegation.accept(h.root, goal, self.watch)
        agent = h.world.agents[reviewer]
        for row in rows or [success()]:
            h.world.add_entry(agent, row, agent["current_turn"])
        answer = "The value file is wrong.\n" + verdict
        h.finish(reviewer, answer)
        if closed:
            h.world.close_worker(reviewer)
        if unlisted:
            # A chat not loaded again after the runtime restarted lists no background work.
            shown = h.world.agent_obj

            def restarted(seat):
                view = shown(seat)
                if view["id"] == reviewer:
                    del view["backgroundWork"]
                return view

            self.enterContext(patch.object(h.world, "agent_obj", side_effect=restarted))
        h.world.write()
        return dict(goal=goal, reviewer=reviewer, answer=answer, commit=commit, assignment=assignment,
                    frozen=frozen, job=job, place=place, repeat=repeat)

    def _propose_check(self, frozen, commit, assignment):
        h = self.h
        brief = h.root / ("brief-" + commit)
        brief.write_text("QA • SYN-2 • Review the frozen result\nVerify the file.")
        bundle = h.root / ("bundle-" + commit)
        bundle.mkdir(mode=0o700)
        (bundle / "links").mkdir(mode=0o700)
        (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
        # Earlier reports are read through the numbered links of the bundle.
        for number, evidence in enumerate(sorted(h.root.glob("*.evidence.json")), 2):
            (bundle / f"links/{number:04}").symlink_to(os.path.relpath(evidence, bundle / "links"))
        read = ", ".join("links/" + link.name for link in sorted((bundle / "links").iterdir()))
        (bundle / "QA.md").write_text(f"Verified QA v1\nCheckout: {frozen}\nCommit: {commit}\nRead {read}.\n")
        (bundle / "QA.md").chmod(0o600)
        return lifecycle.cycle(h.root, "SYN-1", "SYN-2", "QA", brief, bundle, None, pending_writer=assignment)

    def _fail_builder_and_correct(self, check):
        """Record the open builder order as failed, start its correction and let it commit."""
        h, case = self.h, self.case
        record, evidence = h.record(case.root, executor=case.worker, evidence={"revision": check["commit"]})
        history = [dict(assignment_id=record["assignment_id"], goal_id=case.root, evidence=evidence,
                        rejected_commit=check["commit"], findings="Repair the value", round=1)]
        job, place, _ = h.native_bundle_and_intent(
            goal="fix", original_goal=case.root, original_route=h.route(), worker=case.worker,
            rejected_commit=check["commit"], original_commit=h.original_commit, findings="Repair the value",
            title="SWE • SYN-2 • Repair", history=history, expires_seconds=1800,
            workspace_digest="1" * 64, module_digest="2" * 64)
        place.write_text(json.dumps(dict(json.loads(place.read_text()), delivery_id=self.suite.goal.stem)))
        case.now += 400
        self.assertEqual(h.deliver(job, place)["status"], "accepted")
        h.world.process_requests()
        return h.commit_file("value", "corrected")

    def _effects(self):
        """Everything a send, a renewal or a charge would change."""
        h = self.h
        return (len(h.world.requests()), len(h.world.agents), self.case.charges(),
                sum(len(agent["messages"]) for agent in h.world.agents.values()))

    def _record_rejection(self, check, *, lead=None, outcome="intervention", **changes):
        facts = dict(role="QA", revision=check["commit"], answer=check["answer"],
                     verdict="unconfirmed_reject")
        lead = lead or self.terms["owner"]
        with patch.dict(os.environ, PASEO_AGENT_ID=lead):
            return self.h.record(check["goal"], outcome=outcome, verifier=lead,
                                 executor=check["reviewer"], evidence={**facts, **changes})[0]

    def test_rejection_is_recorded_after_the_builder_was_settled_as_failed(self):
        h = self.h
        check = self._checked()
        corrected = self._fail_builder_and_correct(check)
        order = h.state(check["goal"])
        before = self._effects()
        self.assertEqual(check["repeat"]()["status"], "review_unconfirmed")
        self.assertEqual(check["repeat"]()["status"], "review_unconfirmed")
        self.assertEqual(self._effects(), before)
        kept = h.state(check["goal"])
        self.assertTrue(kept["review_end"]["adverse"])
        self.assertEqual((kept["delivery"], kept["attempts"]), (order["delivery"], order["attempts"]))
        for change in (dict(answer="Another answer.\nREJECT"), dict(lead=str(uuid.uuid4()))):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "independent|matching|exact"):
                self._record_rejection(check, **change)
        self.assertTrue(self._record_rejection(check)["recorded"])
        self.assertFalse(self._record_rejection(check)["recorded"])
        # The next check of the corrected revision gets the rejection as an earlier report.
        h.finish(self.case.worker, "Corrected.")
        h.git_at(check["frozen"], "reset", "--hard", corrected)
        writer = h.state("fix")["attempts"][-1]["assignment_id"]
        proposal = self._propose_check(check["frozen"], corrected, writer)
        self.assertIn("The value file is wrong.", proposal["assignment"]["brief"])
        job, place = self.suite.files(proposal)
        self.assertEqual(h.deliver(job, place, binding=fixture.QA, excluded=("red",))["status"], "accepted")

    def test_closed_rejection_survives_ended_commands_and_a_restart(self):
        h = self.h
        check = self._checked(rows=_finished_rows(), unlisted=True)
        self._fail_builder_and_correct(check)
        before = self._effects()
        self.assertEqual(check["repeat"]()["status"], "review_unconfirmed")
        end = h.state(check["goal"])["review_end"]
        self.assertTrue(end["adverse"] and end["cleanup"])
        self.assertEqual(self._effects(), before)
        for verdict, outcome in (("pass", "verified"), ("reject", "failed")):
            with self.subTest(verdict=verdict), self.assertRaises(ValueError):
                self._record_rejection(check, verdict=verdict, outcome=outcome)
        self.assertTrue(self._record_rejection(check)["recorded"])

    def test_ended_commands_and_a_restart_hold_any_other_end(self):
        for changes in (dict(verdict="PASS"), dict(verdict="HOLD"), dict(closed=False)):
            with self.subTest(**changes):
                self.doCleanups()
                self.setUp()
                check = self._checked(rows=_finished_rows(), unlisted=True, **changes)
                self._fail_builder_and_correct(check)
                order, before = self.h.state(check["goal"]), self._effects()
                with self.assertRaisesRegex(ValueError, "may still be running"):
                    check["repeat"]()
                self.assertEqual((self.h.state(check["goal"]), self._effects()), (order, before))

    def test_settled_builder_keeps_only_an_exact_rejection(self):
        for verdict in ("PASS", "HOLD"):
            with self.subTest(verdict=verdict):
                self.doCleanups()
                self.setUp()
                check = self._checked(verdict)
                self._fail_builder_and_correct(check)
                order, before = self.h.state(check["goal"]), self._effects()
                with self.assertRaisesRegex(ValueError, "Preserve the reassessed writer hold"):
                    check["repeat"]()
                self.assertEqual((self.h.state(check["goal"]), self._effects()), (order, before))

    def test_settled_builder_refuses_another_lead_chat_revision_or_attempt(self):
        h = self.h
        check = self._checked()
        corrected = self._fail_builder_and_correct(check)
        order, before = h.state(check["goal"]), self._effects()

        def refused(message):
            with self.assertRaisesRegex(ValueError, message):
                check["repeat"]()
            self.assertEqual(self._effects(), before)

        with patch.dict(os.environ, PASEO_AGENT_ID=str(uuid.uuid4())):
            refused("watched supervised placement")
        original = check["place"].read_text()
        check["place"].write_text(json.dumps(dict(json.loads(original), commit=corrected)))
        refused("header does not match")
        check["place"].write_text(original)
        self._rewrite(check["goal"], lambda state: state["attempts"].append(dict(state["attempts"][-1])))
        refused("original watched review")
        self._rewrite(check["goal"], lambda state: state.update(order))
        agent = h.world.agents[check["reviewer"]]
        saved = json.loads(json.dumps(agent))
        h.world.add_entry(agent, h.world.peer(self.terms["owner"], "Look again.", str(uuid.uuid4())), "later")
        h.world.write()
        refused("input|reply")
        agent.clear()
        agent.update(saved)
        h.world.write()
        self.assertEqual(h.state(check["goal"]), order)
        self.assertEqual(check["repeat"]()["status"], "review_unconfirmed")

    def _rewrite(self, goal, change):
        """Damage one stored order of the temporary ledger."""
        with team.guidance._history(self.h.project) as db:
            body, = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
            state = json.loads(body)
            change(state)
            db.execute("UPDATE dispatch SET body=? WHERE goal=?", (json.dumps(state, sort_keys=True), goal))

    def test_settled_builder_must_be_the_failed_unchanged_writer(self):
        check = self._checked()
        self._fail_builder_and_correct(check)
        goal, writer = check["goal"], check["assignment"]
        self.assertEqual(self.h.state(goal)["delivery"]["review"]["writer"], writer)
        place = json.loads(check["place"].read_text())
        review = self.h.state(goal)["delivery"]["review"]

        def kept(db, *, placed=place, **changes):
            return team.rejected(db, placed, {**review, **changes})

        with team.guidance._history(self.h.project) as db:
            self.assertEqual(kept(db), review)
            for change in (dict(initial=False), dict(role="AUD"), dict(component="part"),
                           dict(writer="0" * 64), dict(revision="0" * 40), dict(writer_state="0" * 64),
                           dict(placed=dict(place, pending_writer="0" * 64))):
                with self.subTest(change=change), self.assertRaisesRegex(ValueError, "writer_unsettled"):
                    kept(db, **change)
            # Open, verified or any other result gives no way past the normal check.
            for outcome in (None, "verified", "inconclusive", "intervention"):
                with self.subTest(outcome=outcome):
                    db.execute("SAVEPOINT other")
                    if outcome:
                        db.execute("UPDATE results SET outcome=? WHERE assignment_id=?", (outcome, writer))
                    else:
                        db.execute("DELETE FROM results WHERE assignment_id=?", (writer,))
                    with self.assertRaisesRegex(ValueError, "writer_unsettled"):
                        kept(db)
                    db.execute("ROLLBACK TO other")
        # The stored writer order must still be the one the check was placed on.
        self._rewrite(self.case.root, lambda state: state.update(changed=True))
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            check["repeat"]()

    def test_frozen_scope_and_stops(self):
        frozen, commit, assignment = self._frozen()
        with delivery._snapshot(self.h.project) as db:

            def read():
                return team.pending(
                    db, self.suite.goal.stem, "SYN-2", assignment, commit
                )

            self.assertEqual(read()["writer"], assignment)
            (frozen / "drift").write_text("unapproved")
            with self.assertRaises(ValueError):
                read()
            (frozen / "drift").unlink()
            self.suite.goal.write_text(
                json.dumps(
                    dict(json.loads(self.suite.goal.read_text()), status="revoked")
                )
            )
            with self.assertRaisesRegex(ValueError, "revoked"):
                read()

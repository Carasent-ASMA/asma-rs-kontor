"""One approved ticket can deliver a reviewed module and its generated CLI."""

import json
import unittest
from unittest.mock import patch

import test_fleet_lead_goal as direct
import test_fleet_supervised_corrections as host
from kontor_fleet import delivery, dispatch, guidance, lead_goal, lifecycle


WALL_CLOCK = delivery.now
TASK = "SYN-2"
BIND = host.BINDING_SWE


class Components(unittest.TestCase):
    """Exercise the real dispatcher, Git, native double and result reader."""

    def setUp(self) -> None:
        self.c = c = direct.LeadGoal()
        c.setUp()
        self.addCleanup(c.doCleanups)
        self.h = h = c.h
        self.src = h.root / "source-repo"
        self.cli = h.root / "companion"
        h.git_at(h.workspace, "worktree", "add", "-qb", "companion",
                 str(self.cli))
        self.roots = {"module": h.cwd, "cli": self.cli}
        self.origins = {}
        for key, root in self.roots.items():
            url = f"git@example.org:example/{key}.git"
            h.git_at(root, "remote", "add", "origin", url)
            h.git_at(root, "update-ref", "refs/remotes/origin/main", "HEAD")
            h.git_at(root, "branch", "--set-upstream-to=origin/main")
            self.origins[key] = dict(
                common=lifecycle._repository(root), origin=url,
                branch=h.git_at(root, "branch", "--show-current"),
                upstream="refs/remotes/origin/main",
                dependencies=[] if key == "module" else ["module"],
            )
        native = h.world.paseo

        def list_both(args):
            result = native(args)
            if args[:2] == ["workspace", "ls"]:
                row, = json.loads(result.stdout)
                cli = dict(row, name="TSW • SYN-2 • cli",
                           workspaceId="w-cli", cwd=str(self.cli))
                result.stdout = json.dumps([row, cli])
            return result

        self.enterContext(patch.object(h.world, "paseo", list_both))
        c.begin(merge=True, release="this Mac", result=(
            "Build and integrate the module, regenerate the CLI and "
            "verify the exact pair before release."))
        self.plan = {key: dict(
            cwd=str(root), workspace_id="w" if key == "module" else "w-cli",
            baseline=h.git_at(root, "rev-parse", "HEAD"),
            result=f"Verify the {key} component",
        ) for key, root in self.roots.items()}
        self.order = dict(c.order, components={TASK: self.plan})

    def adapter(self, config, checkouts, revisions=None):
        """Model a separately installed project reader, never run Git code."""
        self.assertEqual(checkouts, {k: str(v) for k, v in self.roots.items()})
        outputs = {}
        if revisions and "cli" in revisions:
            ref = revisions["cli"]
            pin = self.h.git_at(self.cli, "show", ref + ":pin")
            if pin != revisions["module"]:
                raise ValueError("stale pin")
            path = ".agents/skills/check/SKILL.md"
            rendered = self.h.git_at(self.cli, "show", ref + ":" + path)
            if rendered != "generated " + pin:
                raise ValueError("stale output")
            outputs["cli"] = {
                path: self.h.git_at(self.cli, "rev-parse", ref + ":" + path)}
        return dict(repositories=self.origins, outputs=outputs)

    def enroll(self):
        """Start an ordinary builder using the planner's original task."""
        c = self.c
        self.assertEqual(c.plan()["status"], "active")
        c.case.start()
        return c.case.root

    def settle(self, order, root, *, reject=False, message="Ready for checks", report=None):
        """Obtain both distinct terminal answers and their sealed receipts."""
        h, c = self.h, self.c
        worker = h.state(order)["attempts"][-1]["agent_id"]
        h.world.process_requests()
        h.finish(worker, message)
        rev = h.git_at(root, "rev-parse", "HEAD")
        h.record(order, outcome="verified", executor=worker,
                 evidence={"revision": rev})
        h.world.close_worker(worker)
        h.world.write()
        suite = c.suite
        suite.receipt = h.root / (order + ".evidence.json")
        suite.commit, suite.writer, c.case.worker = rev, order, worker
        with patch.object(h, "cwd", root):
            qa = c.checked("QA", "reject" if reject else "pass", report=report)
            qa_id = c.reviewed[0]
            aud = c.checked("AUD", report=report)
            self.assertEqual(len({c.lead, worker, qa_id, c.reviewed[0]}), 4)
        return dict(writer=str(suite.receipt), checks=[str(qa), str(aud)])

    def build(self, *, reject=False):
        """Settle the initial module revision with the active enrollment."""
        order = self.enroll()
        self.h.commit_file("change", "v1")
        return self.settle(order, self.h.cwd, reject=reject)

    def advance(self, name="dependency"):
        """Advance the tracked integration input without moving the writer."""
        h = self.h
        (self.src / name).write_text("upstream " + name)
        h.git_at(self.src, "add", "--", name)
        h.git_at(self.src, "commit", "-qm", "New base")
        h.git_at(self.src, "update-ref", "refs/remotes/origin/main", "HEAD")
        return h.git_at(self.src, "rev-parse", "HEAD")

    def files(self, goal, key="module", *, follows=None):
        """Generate a fresh linked placement using existing SWE instructions."""
        h, root = self.h, self.roots[key]
        rev = h.git_at(root, "rev-parse", "HEAD")
        bundle = h.root / ("swe-" + goal)
        digest, directive = host.write_swe_bundle(
            bundle, cwd=root, commit=rev, workspace=h.workspace,
            workspace_commit=h.workspace_commit)
        job = h.write_assignment(
            goal, "SWE", "implementation", "consequential",
            "SWE • SYN-2 • Integrate the approved revision\n" + directive)
        place = h.write_placement(goal, commit=rev, bundle=bundle,
                                  digest=digest, expires=self.c.case.hard)
        raw = json.loads(place.read_text())
        if key != "module":
            raw.update(cwd=str(root), component=key, workspace_id="w-cli")
        if follows:
            raw["follows"] = follows
        place.write_text(json.dumps(raw))
        return job, place

    def test_checked_successor(self):
        """Two integrated revisions keep the original Goal, orders and cost."""
        proof = self.build()
        first = self.h.state(self.c.case.root)["delivery"]["id"]
        for index in range(2):
            base = self.advance("AGENTS.md" if not index else "next")
            name = "integrate-" + str(index)
            files = self.files(name, follows=dict(proof, base=base))
            before = self.c.case.charges()
            preview = delivery.preflight(self.h.root, BIND, *files)
            self.assertEqual(preview["status"], "ready", preview)
            for _ in range(2):
                self.assertEqual(self.h.deliver(*files)["status"], "accepted")
            state = self.h.state(name)
            self.assertEqual(state["delivery"]["id"], first)
            # An accepted order does not prove it integrated the named input.
            with self.assertRaises(guidance.GuidanceError):
                lifecycle.writer_result(state, {"revision":
                    self.h.git_at(self.h.cwd, "rev-parse", "HEAD")})
            self.assertNotIn("correction_proof", state)
            self.assertEqual(self.c.case.charges(), before + 1)
            self.h.git_at(self.h.cwd, "merge", "-q", "--no-edit", base)
            proof = self.settle(name, self.h.cwd)
            self.assertEqual(self.c.case.charges(), before + 3)
            self.assertEqual(self.publish("module", proof["checks"])["status"],
                             "verified")

    def publish(self, key, checks):
        root = self.roots[key]
        rev = self.h.git_at(root, "rev-parse", "HEAD")
        return lead_goal.release_check(self.c.watch, TASK, rev, checks,
                                       source=root, repository="example/"+key)

    def test_renew_components(self):
        """The approved planner can rebind unchanged work to a new result."""
        from kontor_fleet import integration

        with patch.object(integration, "adapter", self.adapter), \
                patch.object(integration, "project_config", return_value=self.h.root):
            c = self.c
            first = c.plan(self.order)
            identity = first["delivery_id"]
            original = delivery._read(identity, envelope=True)
            c.tap("save", draft=dict(direct.DRAFT, result="Also verify catalog compatibility."))
            revised = c.plan(self.order)
            self.assertEqual(revised.get("delivery_id"), identity, revised)
            renewal = delivery._read(identity, envelope=True)
            revised_plan = integration.plan(renewal, TASK)
            self.assertEqual(revised_plan["result"], guidance._hash(c.goal()["result"]))
            self.assertEqual(revised_plan["parts"], integration.plan(original, TASK)["parts"])
            self.assertIn([guidance._hash(original["terms"]), guidance._hash(original["lifecycle"])],
                          renewal["versions"])
            c.finish()
            c.tap("done")
            c.begin(name="Second goal", result="Verify the CLI and module again.")
            next_plan = c.plan(self.order)
            self.assertEqual(next_plan.get("delivery_id"), identity, next_plan)
            active = delivery._read(identity, envelope=True)
            self.assertEqual(integration.plan(active, TASK)["authorization"],
                             lead_goal._authorization(c.goal()))
            self.assertNotEqual(active["lifecycle"]["authorization"],
                                renewal["lifecycle"]["authorization"])
            self.assertEqual(c.plan(self.order), next_plan)

    def test_publication_repository_is_not_a_config_path(self):
        """Project enrollment resolves a local path. Publication needs a slug."""
        from pathlib import Path
        from kontor_fleet.__main__ import _commands

        parser = _commands()
        path = parser.parse_args(["bind", "--repository", "."])
        self.assertEqual(path.repository, Path("."))
        for mode in (["publication", "--title", TASK],
                     ["release-check", "--task", TASK, "--check", "receipt"]):
            args = parser.parse_args(["goal", *mode, "--revision", "f" * 40,
                                      "--repository", "example/module", "--source", "."])
            self.assertEqual(args.publication_repository, "example/module")
            self.assertIsNone(getattr(args, "repository", None))
            self.assertEqual(args.source, Path("."))

    def test_stopped_component_history(self):
        """Stopping ends authority, without blocking unrelated later work."""
        from kontor_fleet import integration

        self.enterContext(patch.object(delivery, "now", WALL_CLOCK))
        c, h = self.c, self.h
        self.assertEqual(c.plan()["status"], "active")
        self.prepare_parallel()
        c.tap("stop")
        h.git_at(h.workspace, "worktree", "remove", str(self.cli))
        c.begin(name="Later work", result="Verify a separate ticket.")
        sibling = h.root / "SYN-3"
        h.git_at(h.cwd, "worktree", "add", "-qb", "sibling", str(sibling))
        task = dict(c.order["tasks"][TASK], cwd=str(sibling), workspace_id="wks_SYN-3")
        order = dict(c.order, tasks={"SYN-3": task})
        new = c.plan(order)
        self.assertEqual(new.get("status"), "active", new)
        record = delivery._read(new["delivery_id"], envelope=True)
        with self.assertRaises(ValueError):
            integration.current(record, TASK, None)
        self.assertEqual(record["lifecycle"]["components"][TASK]["retired"], "stopped")
        self.assertEqual(c.plan(order), new)

        self.assertNotEqual(c.finish(h.root / "absent")["status"], "done")
        native = h.world.paseo

        def list_sibling(args):
            result = native(args)
            if args[:2] == ["workspace", "ls"]:
                rows = json.loads(result.stdout)
                rows.append(dict(rows[0], name="TSW • SYN-3",
                                 workspaceId="wks_SYN-3", cwd=str(sibling)))
                result.stdout = json.dumps(rows)
            return result

        self.enterContext(patch.object(h.world, "paseo", list_sibling))
        bundle = h.root / "next-bundle"
        rev = h.git_at(sibling, "rev-parse", "HEAD")
        digest, directive = host.write_swe_bundle(
            bundle, cwd=sibling, commit=rev, workspace=h.workspace, workspace_commit=h.workspace_commit)
        job = h.write_assignment("second", "SWE", "implementation", "consequential",
                                 "SWE • SYN-3 • Do independent work\n" + directive)
        place = h.write_placement("second", task="SYN-3", commit=rev, bundle=bundle,
                                  digest=digest, expires=c.case.hard)
        place.write_text(json.dumps(dict(json.loads(place.read_text()), cwd=str(sibling),
                                          workspace_id="wks_SYN-3")))
        self.assertEqual(h.deliver(job, place)["status"], "accepted")
        h.world.process_requests()
        (sibling / "value").write_text("1")
        h.git_at(sibling, "add", "value")
        h.git_at(sibling, "commit", "-qm", "SYN-3 Independent change")
        c.suite.review_task = "SYN-3"
        checks = self.settle("second", sibling)["checks"]
        self.assertEqual(c.finish(*checks)["status"], "done")
        self.assertIn("SYN-2", c.goal()["now"])
        self.assertIn("stopped", c.goal()["now"])

    def test_completed_component_history(self):
        """A proven, retired task cannot require its old worktrees forever."""
        from kontor_fleet import integration

        self.enterContext(patch.object(delivery, "now", WALL_CLOCK))
        c, h = self.c, self.h
        module = self.build()
        self.prepare_parallel()
        self.start_component("cli")
        rev = h.git_at(h.cwd, "rev-parse", "HEAD")
        self.render(rev)
        companion = self.settle("companion", self.cli)
        checks = module["checks"] + companion["checks"]
        h.git_at(h.cwd, "update-ref", "refs/remotes/origin/main", rev)
        self.assertEqual(c.finish(*checks)["status"], "done")
        h.git_at(h.workspace, "worktree", "remove", str(self.cli))
        c.begin(name="Later work", result="Verify a separate ticket.")
        order = dict(c.order, tasks=c.second_task())
        new = c.plan(order)
        self.assertEqual(new.get("status"), "active", new)
        record = delivery._read(new["delivery_id"], envelope=True)
        with self.assertRaises(ValueError):
            integration.current(record, TASK, None)
        self.assertNotEqual(c.finish(*checks)["status"], "done")
        self.assertEqual(c.plan(order), new)

    def test_plugin_publication(self):
        """The plugin lives below the top of the approved checkout."""
        import os
        from kontor_fleet import publication

        h = self.h
        order = self.enroll()
        plugin = h.cwd / "apps/paseo-plugin"
        (plugin / "scripts").mkdir(parents=True)
        (plugin / "scripts/install.mjs").write_text("export {}")
        h.git_at(h.cwd, "add", "apps")
        h.git_at(h.cwd, "commit", "-qm", "SYN-2 Install checked plugin")
        proofs = self.settle(order, h.cwd)
        with patch.dict(os.environ, KONTOR_RELEASE_CHECKS=json.dumps(proofs["checks"])):
            result = publication.check(self.c.watch, None, None, plugin)
            self.assertEqual(result["status"], "verified")
            (plugin / "scripts/install.mjs").write_text("changed")
            with self.assertRaises(ValueError):
                publication.check(self.c.watch, None, None, plugin)

    def test_unmanaged_checkout(self):
        """Primary clones and detached worktrees cannot replace a writer."""
        from kontor_fleet import integration

        with self.assertRaisesRegex(ValueError, "checkout_changed"):
            integration.checkout(self.src)
        self.h.git_at(self.cli, "switch", "--detach")
        with self.assertRaisesRegex(ValueError, "checkout_changed"):
            integration.checkout(self.cli)

    def test_remounted_checkout(self):
        """Device numbering may change while the directory stays intact."""
        from kontor_fleet import integration

        root = self.h.cwd
        before = integration.checkout(root)
        original = type(root).stat
        changed = set()

        def remounted(path, **kwargs):
            info = original(path, **kwargs)
            if path not in (root, root / ".git", type(root)(before["git_dir"])):
                return info
            changed.add(path)

            class Remounted:
                st_dev = info.st_dev + 1

                def __getattr__(self, name):
                    return getattr(info, name)

            return Remounted()

        with patch.object(type(root), "stat", remounted):
            self.assertEqual(integration.checkout(root), before)
        self.assertEqual(len(changed), 3)
        sibling = root.with_name("saved")
        root.rename(sibling)
        try:
            root.mkdir()
            (root / ".git").write_bytes((sibling / ".git").read_bytes())
            self.assertNotEqual(integration.checkout(root), before)
        finally:
            (root / ".git").unlink()
            root.rmdir()
            sibling.rename(root)

    def test_pair(self):
        """A second managed repo keeps its own builder, checks and pin."""
        # The native helper uses wall time. Each new reservation must
        # advance with it, even when the full scenario spans several leases.
        self.enterContext(patch.object(delivery, "now", WALL_CLOCK))
        module = self.build()
        with patch("kontor_fleet.integration.adapter", self.adapter), \
                patch("kontor_fleet.integration.project_config",
                      return_value=self.h.root):
            plan = self.c.plan(self.order)
            self.assertEqual(plan["status"], "active", plan)
            self.assertEqual(self.c.plan(self.order), plan)
            self.assertNotEqual(self.c.finish(*module["checks"])["status"],
                                "done")
            with self.assertRaisesRegex(ValueError, "check_unproven"):
                lead_goal.release_check(
                    self.c.watch, TASK, self.h.git_at(self.h.cwd, "rev-parse", "HEAD"),
                    module["checks"], source=self.src, repository="example/module")
            files = self.files("companion", "cli")
            self.assertEqual(self.h.deliver(*files)["status"], "accepted")
            rev = self.h.git_at(self.h.cwd, "rev-parse", "HEAD")
            self.render(rev)
            companion = self.settle("companion", self.cli)
            checks = module["checks"] + companion["checks"]
            with self.assertRaises(ValueError):
                self.publish("cli", checks[:-1])
            with self.assertRaisesRegex(ValueError, "repository_mismatch"):
                lead_goal.release_check(
                    self.c.watch, TASK, rev, checks, source=self.cli,
                    repository="example/module")
            approved = lead_goal.release_check(
                self.c.watch, TASK, rev, checks, source=self.src,
                repository="example/module")
            self.assertEqual(approved["repository"], "example/module")
            with self.assertRaisesRegex(ValueError, "repository_mismatch"):
                lead_goal.release_check(
                    self.c.watch, TASK, rev, checks, lead_goal.THIS_MAC,
                    source=self.src, repository="example/module")
            self.assertEqual(self.publish("module", checks)["status"],
                             "verified")
            with self.assertRaisesRegex(ValueError, "dependency_unpublished"):
                self.publish("cli", checks)
            self.h.git_at(self.src, "merge", "--ff-only", rev)
            self.h.git_at(self.src, "update-ref", "refs/remotes/origin/main", rev)
            self.assertEqual(self.publish("cli", checks)["status"], "verified")
            before = self.counts()
            for i in range(5):
                self.advance("unrelated-" + str(i))
                self.assertEqual(self.publish("cli", checks)["status"],
                                 "verified")
            self.assertEqual(before, self.counts())
            # Integrate a real dependency change. The first companion now
            # points at the previous revision and its pair proof must expire.
            base = self.advance("api")
            files = self.files("api", follows=dict(module, base=base))
            self.assertEqual(self.h.deliver(*files)["status"], "accepted")
            self.h.git_at(self.h.cwd, "merge", "-q", "--no-edit", base)
            module = self.settle("api", self.h.cwd)
            stale = module["checks"] + companion["checks"]
            with self.assertRaisesRegex(ValueError, "combination_changed"):
                self.publish("cli", stale)
            self.assertNotEqual(self.c.finish(*stale)["status"], "done")
            cli_base = self.plan["cli"]["baseline"]
            files = self.files("refresh", "cli",
                               follows=dict(companion, base=cli_base))
            self.assertEqual(self.h.deliver(*files)["status"], "accepted")
            self.render(self.h.git_at(self.h.cwd, "rev-parse", "HEAD"))
            companion = self.settle("refresh", self.cli)
            checks = module["checks"] + companion["checks"]
            self.h.git_at(self.h.cwd, "update-ref", "refs/remotes/origin/main", "HEAD")
            self.assertEqual(self.publish("cli", checks)["status"], "verified")
            self.assertEqual(self.c.finish(*checks)["status"], "done")

    def render(self, rev):
        """Create the exact generated mirror of this dependency."""
        output = self.cli / ".agents/skills/check/SKILL.md"
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text("generated " + rev)
        (self.cli / "pin").write_text(rev)
        self.h.git_at(self.cli, "add", "--", "pin", str(output))
        self.h.git_at(self.cli, "commit", "-qm", "SYN-2 Regenerate")

    def test_squash(self):
        """Identical trees on different commits still need fresh reviews."""
        proof = self.build()
        h = self.h
        previous = h.git_at(h.cwd, "rev-parse", "HEAD")
        h.git_at(self.src, "merge", "-q", "--squash", previous)
        h.git_at(self.src, "commit", "-qm", "Published result")
        base = h.git_at(self.src, "rev-parse", "HEAD")
        h.git_at(self.src, "update-ref", "refs/remotes/origin/main", base)
        h.git_at(h.cwd, "reset", "--keep", base)
        self.assertNotEqual(previous, base)
        files = self.files("squash", follows=dict(proof, base=base))
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        with self.assertRaises(ValueError):
            self.publish("module", proof["checks"])
        fresh = self.settle("squash", h.cwd)
        with self.assertRaises(ValueError):
            self.publish("module", proof["checks"])
        self.assertEqual(self.publish("module", fresh["checks"])["status"],
                         "verified")

    def counts(self):
        """Read durable reservations, debits and actual native sends."""
        with delivery._snapshot(self.h.project) as db:
            orders = db.execute("SELECT count(*) FROM dispatch").fetchone()[0]
        sends = sum(m["kind"] == "order"
                    for a in self.h.world.agents.values()
                    for m in a["messages"])
        return orders, self.c.case.charges(), sends

    def test_rejected_qa(self):
        """A sealed negative verdict is a completed review, never approval."""
        proof = self.build(reject=True)
        files = self.files("refused", follows=dict(proof, base=self.advance()))
        before = self.counts()
        self.assertEqual(delivery.preflight(
            self.h.root, BIND, *files)["reason"], "check_unproven")
        with self.assertRaises(ValueError):
            self.h.deliver(*files)
        self.assertEqual(before, self.counts())

    def test_rejected_input(self):
        """A completed QA rejection is not a usable dependency."""
        from kontor_fleet import integration
        self.build(reject=True)
        self.prepare_parallel()
        identity = self.h.state(self.c.case.root)["delivery"]["id"]
        record = delivery._read(identity, envelope=True)
        part = integration.current(record, TASK, "cli")
        with delivery._snapshot(self.h.project) as db:
            with self.assertRaisesRegex(ValueError, "writer_unsettled"):
                integration.inputs(db, identity, record, TASK, part)

    def test_crash_and_competitor(self):
        """Recover the reserved effect, then recover its lost reply."""
        proof = dict(self.build(), base=self.advance())
        files = self.files("integrate", follows=proof)
        rival = self.files("competing", follows=proof)
        for request in (files, rival):
            self.assertEqual(delivery.preflight(
                self.h.root, BIND, *request)["status"], "ready")
        before = self.counts()
        save = dispatch._save

        def interrupted(project, goal, state, phase, **kwargs):
            save(project, goal, state, phase, **kwargs)
            if phase == "placing" and kwargs.get("pins"):
                raise RuntimeError("stopped at reservation")

        with patch.object(dispatch, "_save", interrupted):
            with self.assertRaisesRegex(RuntimeError, "reservation"):
                self.h.deliver(*files)
        self.assertEqual(self.counts(), (before[0]+1, before[1]+1, before[2]))
        state = self.h.state("integrate")
        saved = files[1].read_bytes()
        changed = json.loads(saved)
        changed["follows"]["checks"].reverse()
        files[1].write_text(json.dumps(changed))
        with self.assertRaises(ValueError):
            self.h.deliver(*files)
        files[1].write_bytes(saved)
        self.c.case.now += 301
        with self.assertRaises(ValueError):
            self.h.deliver(*rival)
        send = dispatch.reply.send

        def lost(*args):
            send(*args)
            self.h.world.process_requests()
            raise RuntimeError("lost reply")

        with patch.object(dispatch.reply, "send", lost):
            with self.assertRaisesRegex(RuntimeError, "lost reply"):
                self.h.deliver(*files)
        self.c.case.now += 301
        for _ in range(2):
            self.assertEqual(self.h.deliver(*files)["status"], "accepted")
        seen = self.h.state("integrate")
        self.assertEqual(state["delivery"]["effect"], seen["delivery"]["effect"])
        self.assertEqual(self.counts(), tuple(n+1 for n in before))
        self.assertNotIn("correction_proof", seen)

    def test_late_reassessment(self):
        """Serialize an adverse finding at the last send gate."""
        proof = dict(self.build(), base=self.advance())
        files = self.files("integrate", follows=proof)
        before = self.counts()
        send = dispatch.reply.send

        def change(*args):
            self.h.reassess(self.c.case.root)
            return send(*args)

        with patch.object(dispatch.reply, "send", change):
            with self.assertRaises(ValueError):
                self.h.deliver(*files)
        self.assertEqual(self.counts(), (before[0]+1, before[1]+1, before[2]))
        with self.assertRaises(ValueError):
            self.h.deliver(*files)
        self.assertEqual(self.counts(), (before[0]+1, before[1]+1, before[2]))

    def test_reservation_race(self):
        """A newly moved input cannot consume a reservation or debit."""
        proof = dict(self.build(), base=self.advance())
        files = self.files("integrate", follows=proof)
        self.assertEqual(delivery.preflight(
            self.h.root, BIND, *files)["status"], "ready")
        before = self.counts()
        save = dispatch._save
        moves = []

        def moved(project, goal, state, phase, **kwargs):
            if phase == "placing" and kwargs.get("pins"):
                moves.append(self.advance("moved"))
            return save(project, goal, state, phase, **kwargs)

        with patch.object(dispatch, "_save", moved):
            with self.assertRaisesRegex(ValueError, "pinned_refs_mismatch"):
                self.h.deliver(*files)
        self.assertEqual(len(moves), 1)
        self.assertEqual(self.counts(), before)
        self.assertEqual(delivery.preflight(
            self.h.root, BIND, *files)["reason"], "pinned_refs_mismatch")

    def test_pause_at_send(self):
        """A paused mandate preserves spend and suppresses the pending send."""
        proof = dict(self.build(), base=self.advance())
        files = self.files("integrate", follows=proof)
        before = self.counts()
        send = dispatch.reply.send
        def pause(*args):
            self.c.tap("pause")
            return send(*args)

        with patch.object(dispatch.reply, "send", pause):
            with self.assertRaises(ValueError):
                self.h.deliver(*files)
        self.c.case.now += 301
        with self.assertRaises(ValueError):
            self.h.deliver(*files)
        self.assertEqual(self.counts(), (before[0]+1, before[1]+1, before[2]))
        self.c.tap("resume")
        self.assertEqual(self.h.deliver(*files)["status"], "accepted")
        self.assertEqual(self.counts(), tuple(n+1 for n in before))

    def prepare_parallel(self):
        """Register both worktrees before the first builder is placed."""
        self.enterContext(patch("kontor_fleet.integration.adapter", self.adapter))
        self.enterContext(patch("kontor_fleet.integration.project_config",
                                return_value=self.h.root))
        planned = self.c.plan(self.order)
        self.assertEqual(planned["status"], "active", planned)

    def start_component(self, key):
        """Dispatch a registered placement to the native double."""
        if key == "module":
            files = self.c.case.job, self.c.case.place
            goal = self.c.case.root
        else:
            files = self.files("companion", key)
            goal = "companion"
        self.assertEqual(self.h.deliver(*files)["status"], "accepted")
        self.h.world.process_requests()
        return self.h.state(goal)["attempts"][-1]["agent_id"]

    def committing_adapter(self, config, checkouts, revisions=None):
        """A concurrent reservation can actually commit during rendering."""
        from contextlib import closing
        import sqlite3

        if revisions and "cli" in revisions:
            file = guidance._state_file(self.h.project, create=False)
            with closing(sqlite3.connect(file, timeout=0)) as conn:
                conn.execute("BEGIN IMMEDIATE")
                conn.execute("CREATE TABLE IF NOT EXISTS concurrent_progress (event TEXT)")
                conn.execute("INSERT INTO concurrent_progress VALUES ('committed')")
                conn.commit()
        return self.adapter(config, checkouts, revisions)

    def test_publication_allows_concurrent_commit(self):
        """A fresh publication render must not starve another writer."""
        module = self.build()
        self.prepare_parallel()
        self.start_component("cli")
        rev = self.h.git_at(self.h.cwd, "rev-parse", "HEAD")
        self.render(rev)
        companion = self.settle("companion", self.cli)
        checks = module["checks"] + companion["checks"]
        self.h.git_at(self.h.cwd, "update-ref", "refs/remotes/origin/main", rev)
        with patch("kontor_fleet.integration.adapter", self.committing_adapter):
            self.assertEqual(self.publish("cli", checks)["status"], "verified")
            self.assertEqual(self.c.finish(*checks)["status"], "done")
        with delivery._snapshot(self.h.project) as db:
            self.assertGreaterEqual(db.execute("SELECT count(*) FROM concurrent_progress").fetchone()[0], 2)

    def test_renderer_does_not_own_writer_lock(self):
        """Renderer work cannot exclude a concurrent reservation."""
        self.build()
        with patch("kontor_fleet.integration.adapter", self.committing_adapter), \
                patch("kontor_fleet.integration.project_config", return_value=self.h.root):
            self.assertEqual(self.c.plan(self.order)["status"], "active")
            files = self.files("companion", "cli")
            self.assertEqual(self.h.deliver(*files)["status"], "accepted")
            self.render(self.h.git_at(self.h.cwd, "rev-parse", "HEAD"))
            self.settle("companion", self.cli)

    def test_generated_prefix(self):
        """A rendered workflow section never authorizes a project edit."""
        from kontor_fleet import verified_qa

        root, git = self.cli, self.h.git_at

        def header(prefix, suffix):
            (root / "AGENTS.md").write_text(prefix + "<!-- template-part: project -->" + suffix)
            git(root, "add", "AGENTS.md")
            git(root, "commit", "-qm", "Change instructions")
            rev = git(root, "rev-parse", "HEAD")
            return rev, {"AGENTS.md": git(root, "rev-parse", rev + ":AGENTS.md")}

        base, _ = header("previous", "project")
        updated, outputs = header("rendered", "project")
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(root, updated, baseline=base)
        verified_qa.writer_checkout(root, updated, baseline=base, generated=outputs)
        changed, outputs = header("rendered", "hand edit")
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(root, changed, baseline=updated, generated=outputs)

    def test_integrated_project_instructions(self):
        """A regenerated prefix must retain the tracked project changes."""
        from kontor_fleet import verified_qa

        root, git = self.cli, self.h.git_at

        def header(prefix, suffix):
            (root / "AGENTS.md").write_text(prefix + "<!-- template-part: project -->" + suffix)
            git(root, "add", "AGENTS.md")
            git(root, "commit", "-qm", "Change instructions")
            rev = git(root, "rev-parse", "HEAD")
            return rev, {"AGENTS.md": git(root, "rev-parse", rev + ":AGENTS.md")}

        base, _ = header("previous", "old")
        upstream, _ = header("previous", "new")
        updated, outputs = header("rendered", "new")
        with self.subTest(project="integrated"):
            verified_qa.writer_checkout(root, updated, baseline=base,
                                        integrated_base=upstream, generated=outputs)
        git(root, "reset", "--keep", upstream)
        reverted, outputs = header("rendered", "old")
        with self.subTest(project="reverted"), self.assertRaisesRegex(
                ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(root, reverted, baseline=base,
                                        integrated_base=upstream, generated=outputs)

    def test_published_pair(self):
        """A reviewed squash between mainline moves can pin the catalog."""
        self.enterContext(patch.object(delivery, "now", WALL_CLOCK))
        proof = self.build()
        h = self.h
        previous = h.git_at(h.cwd, "rev-parse", "HEAD")
        self.advance("before")
        h.git_at(self.src, "merge", "-q", "--squash", previous)
        h.git_at(self.src, "commit", "-qm", "Published result")
        base = h.git_at(self.src, "rev-parse", "HEAD")
        self.advance("after")
        h.git_at(h.cwd, "reset", "--keep", base)
        files = self.files("published", follows=dict(proof, base=base))
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        with self.assertRaises(ValueError):
            self.publish("module", proof["checks"])
        module = self.settle("published", h.cwd)
        self.prepare_parallel()
        self.start_component("cli")
        self.render(base)
        companion = self.settle("companion", self.cli)
        checks = module["checks"] + companion["checks"]
        self.assertEqual(self.publish("cli", checks)["status"], "verified")
        self.assertEqual(self.c.finish(*checks)["status"], "done")

    def test_final_stop(self):
        """Pause after the final deadline read but before the transport."""
        files = self.files("final-stop", follows=dict(self.build(), base=self.advance()))
        before = self.counts()
        deadline, send = dispatch._deadline, dispatch.reply.send
        paused = False

        def pause(place, reason=None):
            nonlocal paused
            deadline(place, reason)
            if not paused and reason == dispatch._CHECKS_EXPIRED:
                self.c.tap("pause")
                paused = True

        def at_send(*args):
            with patch.object(dispatch, "_deadline", pause):
                return send(*args)

        with patch.object(dispatch.reply, "send", at_send), self.assertRaises(ValueError):
            self.h.deliver(*files)
        self.assertTrue(paused)
        self.assertEqual(self.counts(), (before[0] + 1, before[1] + 1, before[2]))

    def test_generated_removals(self):
        """A complete mirror can drop or rename only its own generated files."""
        from kontor_fleet import verified_qa

        root = self.cli
        git = self.h.git_at
        mirrors = [root / name / "skills" / "check" for name in (".github", ".agents")]
        for folder in mirrors:
            folder.mkdir(parents=True)
            for name in ("old", "removed", "SKILL.md"):
                (folder / name).write_text(name)
        local = root / ".agents/skills/local/SKILL.md"
        local.parent.mkdir()
        local.write_text("keep")
        git(root, "add", ".")
        git(root, "commit", "-qm", "Old mirrors")
        base = git(root, "rev-parse", "HEAD")
        for folder in mirrors:
            (folder / "old").rename(folder / "new")
            (folder / "removed").unlink()
        git(root, "add", ".")
        git(root, "commit", "-qm", "Regenerate both trees")
        revision = git(root, "rev-parse", "HEAD")
        outputs = {str(f.relative_to(root)): git(root, "hash-object", str(f))
                   for group in mirrors for f in group.iterdir()}
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(root, revision, baseline=base)
        verified_qa.writer_checkout(root, revision, baseline=base, generated=outputs)
        local.unlink()
        git(root, "commit", "-qam", "Unrelated removal")
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(root, git(root, "rev-parse", "HEAD"),
                                        baseline=revision, generated=outputs)

    def test_intermediate_merge(self):
        """An exact upstream integration may precede the final build commit."""
        from kontor_fleet import verified_qa

        h = self.h
        original = h.git_at(h.cwd, "rev-parse", "HEAD")
        h.commit_file("work", "content")
        base = self.advance("AGENTS.md")
        h.git_at(h.cwd, "merge", "-q", "--no-edit", base)
        revision = h.commit_file("result", "generated")
        verified_qa.writer_checkout(h.cwd, revision, baseline=original, integrated_base=base)
        h.commit_file("AGENTS.md", "temporary hand edit")
        restored = h.commit_file("AGENTS.md", h.git_at(h.cwd, "show", base + ":AGENTS.md"))
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(h.cwd, restored, baseline=original, integrated_base=base)

    def test_guarded_inputs(self):
        """Only attested generated files and exact upstream files may change."""
        from kontor_fleet import verified_qa

        h = self.h
        original = h.git_at(h.cwd, "rev-parse", "HEAD")
        h.commit_file("work", "content")
        base = self.advance("AGENTS.md")
        h.git_at(h.cwd, "merge", "-q", "--no-edit", base)
        revision = h.git_at(h.cwd, "rev-parse", "HEAD")
        verified_qa.writer_checkout(h.cwd, revision, baseline=original,
                                    integrated_base=base)
        bad = h.commit_file("AGENTS.md", "hand edited")
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(h.cwd, bad, baseline=original,
                                        integrated_base=base)
        self.render(revision)
        cli = h.git_at(self.cli, "rev-parse", "HEAD")
        path = ".agents/skills/check/SKILL.md"
        outputs = {path: h.git_at(self.cli, "rev-parse", cli + ":" + path)}
        before = self.plan["cli"]["baseline"]
        verified_qa.writer_checkout(self.cli, cli, baseline=before,
                                    generated=outputs)
        with self.assertRaisesRegex(ValueError, "Instruction history drift"):
            verified_qa.writer_checkout(self.cli, cli, baseline=before,
                                        generated={path: "0"*40})

    def test_unauthorized_plan(self):
        """Unregistered worktrees and rewritten tasks remain outside the Goal."""
        self.assertEqual(self.c.plan()["status"], "active")
        files = self.files("unapproved", "cli")
        self.assertNotEqual(delivery.preflight(
            self.h.root, BIND, *files)["status"], "ready")
        changed = dict(self.c.order["tasks"][TASK], cwd=str(self.cli))
        denied = self.c.plan(dict(self.c.order, tasks={TASK: changed}))
        self.assertEqual(denied.get("reason"), "task_fixed", denied)
        with patch("kontor_fleet.integration.project_config",
                   return_value=self.h.root), patch(
                       "kontor_fleet.integration.adapter",
                       side_effect=ValueError("unregistered")):
            denied = self.c.plan(self.order)
        self.assertEqual(denied.get("reason"), "task_placement_invalid", denied)

    def test_component_scopes(self):
        """No second root at one target, no deadlock across targets."""
        self.prepare_parallel()
        module = self.start_component("module")
        cli = self.start_component("cli")
        self.assertNotEqual(module, cli)
        before = self.counts()
        for key in self.roots:
            files = self.files("duplicate-" + key, key)
            with self.assertRaises(ValueError):
                self.h.deliver(*files)
        self.assertEqual(self.counts(), before)

    def test_worker_upstream(self):
        """Issued does not mean the worker may start on a rewritten base."""
        import os
        from unittest.mock import Mock
        from kontor_fleet import delegation

        h = self.h
        h.world.grant = "c" * 64
        prior = self.build()
        base = self.advance()
        self.assertEqual(h.deliver(*self.files("integrate", follows=dict(prior, base=base)))["status"], "accepted")
        child = h.state("integrate")["attempts"][-1]["agent_id"]
        h.world.process_requests()
        watcher = Mock()
        watcher.registration.return_value = h.world.grant
        self.enterContext(patch.dict(os.environ, PASEO_AGENT_ID=child))
        before = self.counts()
        self.assertEqual(delegation.accept(h.root, "integrate", watcher)["base"], base)
        ref = "refs/remotes/origin/main"
        h.git_at(self.src, "update-ref", ref, h.original_commit, base)
        with self.assertRaisesRegex(ValueError, "pinned_refs_mismatch"):
            delegation.accept(h.root, "integrate", watcher)
        h.git_at(self.src, "update-ref", ref, base, h.original_commit)
        self.assertEqual(delegation.accept(h.root, "integrate", watcher)["base"], base)
        self.assertEqual(self.counts(), before)

    def test_same_sha(self):
        """A copied commit, remote and branch do not convey custody."""
        proof = self.build()
        h = self.h
        rev = h.git_at(h.cwd, "rev-parse", "HEAD")
        foreign = h.root / "foreign"
        h.git_at(h.root, "clone", "--quiet", "--no-local", str(h.cwd),
                 str(foreign))
        h.git_at(foreign, "remote", "set-url", "origin",
                 self.origins["module"]["origin"])
        self.assertEqual(h.git_at(foreign, "rev-parse", "HEAD"), rev)
        self.assertNotEqual(lifecycle._repository(foreign),
                            lifecycle._repository(h.cwd))
        with self.assertRaises(ValueError):
            lead_goal.release_check(self.c.watch, TASK, rev, proof["checks"],
                                    source=foreign, repository="example/module")
        parked = h.root / "parked"
        h.git_at(self.src, "worktree", "move", str(h.cwd), str(parked))
        h.git_at(foreign, "branch", "-m", "foreign")
        h.git_at(foreign, "worktree", "add", "-qb", "task", str(h.cwd), rev)
        with self.assertRaises(ValueError):
            self.publish("module", proof["checks"])
        with self.assertRaises(ValueError):
            self.c.suite.propose("QA")


class Legacy(unittest.TestCase):
    """A real repaired checkpoint may require later integration."""

    def test_checkpoint_success(self):
        from types import SimpleNamespace

        import test_fleet_checkpoint_recovery as recovery
        import test_fleet_goal as goals
        import test_fleet_lifecycle as cycles

        case = recovery.CheckpointRecovery()
        suite = cycles.LifecycleTests()
        suite.wait = dispatch.reply.wait
        with patch.object(host, "TOOLING", host.TOOLING.replace(
                "check: QA", "check: QA, audit: AUD")), patch.object(
                host, "POLICY", host.POLICY.replace(
                    "rules:", f"  {cycles.AUD}: check\nrules:")):
            case.setUp()
        self.addCleanup(case.doCleanups)
        h = case.host
        h.git_at(h.cwd, "config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
        h.git_at(h.cwd, "update-ref", "refs/remotes/origin/main", "HEAD")
        h.git_at(h.cwd, "branch", "--set-upstream-to=origin/main")
        goal = goals.delegate(case.grant(), case.place, deadline=None)
        self.assertEqual(case.preview()["status"], "ready")
        self.assertEqual(h.deliver(case.job, case.place)["status"], "accepted")
        worker = h.state("fresh")["attempts"][-1]["agent_id"]
        h.world.process_requests()
        suite.h, suite.goal = h, goal
        suite.case = SimpleNamespace(worker=worker, hard=h.original_deadline)
        suite.settle("fresh", "repaired")
        suite.terms = json.loads(goal.read_text())["terms"]
        suite.extension = dict(
            schema="kontor/lifecycle@1", terms_hash=guidance._hash(suite.terms),
            authorization="b"*64, reviewers={
                "AUD": dict(binding=cycles.AUD, routes=[]),
                "QA": dict(binding=cycles.QA, routes=[])})
        suite.adopt()
        checks = []
        for role in ("QA", "AUD"):
            order = suite.propose(role)["assignment"]["goal_id"]
            suite.verify(role, "pass")
            checks.append(str(h.root / (order + ".evidence.json")))
        fixture = Components()
        fixture.h, fixture.c = h, suite
        fixture.src = h.root / "source-repo"
        fixture.roots = {"module": h.cwd}
        proof = dict(writer=str(suite.receipt), checks=checks,
                     base=fixture.advance())
        missing = fixture.files("ordinary")
        self.assertEqual(delivery.preflight(
            h.root, BIND, *missing)["reason"], "checkpoint_required")
        files = fixture.files("integrate", follows=proof)
        preview = delivery.preflight(h.root, BIND, *files)
        self.assertEqual(preview["status"], "ready", preview)
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        state = h.state("integrate")
        self.assertEqual(state["delivery"]["id"], goal.stem)
        self.assertNotIn("correction_proof", state)
        with delivery._snapshot(h.project) as db:
            history = db.execute(
                "SELECT outcome FROM results ORDER BY sequence").fetchall()
            self.assertEqual([row[0] for row in history],
                             ["failed", "verified", "verified", "verified"])

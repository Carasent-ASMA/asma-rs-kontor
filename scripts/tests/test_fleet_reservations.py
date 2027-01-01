"""Supplementary reservation boundaries on real private Git and SQLite fixtures."""

import json
import os
import unittest
from unittest.mock import patch

import test_fleet_delivery as leases
import test_fleet_goal as grants
import test_fleet_delivery_overlap as shared
from kontor_fleet import delivery, dispatch


class Committed(Exception):
    """End the synthetic test exactly after the reservation and before sending."""


class Boundary(unittest.TestCase):
    def ledger(self, host):
        with delivery._snapshot(host.project) as db:
            rows = db.execute(
                "SELECT goal, json_extract(body,'$.phase'), json_extract(body,'$.delivery.id'), "
                "json_extract(body,'$.delivery.effect'), json_extract(body,'$.slot') "
                "FROM dispatch ORDER BY goal"
            ).fetchall()
            spends = db.execute(
                "SELECT goal, mandate, effect FROM delivery_spend ORDER BY goal"
            ).fetchall()
        self.assertEqual([(a, c, d) for a, b, c, d, e in rows], spends)
        self.assertEqual(len({c for a, b, c, d, e in rows}), 1)
        self.assertEqual(len({d for a, b, c, d, e in rows}), len(rows))
        self.assertEqual(len({e for a, b, c, d, e in rows}), len(rows))
        return rows

    def test_physical_alias_reservation(self):
        x = shared.DeliveryOverlap()
        self.addCleanup(x.doCleanups)
        x.setUp()
        x.start("SYN-2")
        h = x.h
        before = self.ledger(h)
        self.assertEqual(len(before), 1)
        first = h.cwd
        other = x.other
        saved = first.with_name(first.name + "-retained")
        self.assertFalse(os.path.samefile(first, other))
        self.assertFalse(saved.exists())
        save = dispatch._save
        checks = []

        def alias(project, goal, state, phase, **kwargs):
            if goal == "second" and phase == "placing" and kwargs.get("pins"):
                # Remount the first registered path at the last transaction
                # boundary. Both reservations now name the same inode.
                self.assertEqual(state["swe_identity"]["root"], str(other))
                first.rename(saved)
                try:
                    first.symlink_to(other, target_is_directory=True)
                    self.assertTrue(os.path.samefile(first, other))
                    checks.append(True)
                    save(project, goal, state, phase, **kwargs)
                    raise Committed()
                finally:
                    if first.is_symlink():
                        first.unlink()
                    saved.rename(first)
            return save(project, goal, state, phase, **kwargs)

        held = None
        with patch.object(dispatch, "_save", alias):
            try:
                x.start("SYN-3")
            except delivery.Hold as error:
                held = str(error)
            except Committed:
                pass
        self.assertEqual(checks, [True])
        self.assertFalse(os.path.samefile(first, other))
        rows = self.ledger(h)
        self.assertEqual(len(rows), 1, "two writers reserved one physical checkout")
        self.assertEqual(rows, before)
        self.assertIn("checkout_occupied", held or "")

    def test_last_financial_unit(self):
        case = leases.DeliveryTests()
        self.addCleanup(case.doCleanups)
        case.setUp()
        h = case.h
        binding = "team/north/implement"
        policy = h.config / "fleet.yml"
        policy.write_text(
            policy.read_text().replace(
                "rules:",
                "  team/north/implement: build\n  team/north/check: check\nrules:",
            )
        )
        other = h.root / "sibling"
        h.git_at(h.cwd, "worktree", "add", "-qb", "sibling", str(other))
        h.world.sibling = str(other)
        self.enterContext(patch.object(h.world, "paseo", shared.with_sibling(h.world)))
        bundle = h.root / "sibling-bundle"
        digest, directive = shared.host.write_swe_bundle(
            bundle,
            cwd=other,
            commit=h.original_commit,
            workspace=h.workspace,
            workspace_commit=h.workspace_commit,
        )
        job = h.write_assignment(
            "second",
            "SWE",
            "implementation",
            "consequential",
            "SWE • SYN-3 • Do independent work\n" + directive,
        )
        place = h.write_placement(
            "second",
            task="SYN-3",
            commit=h.original_commit,
            bundle=bundle,
            digest=digest,
            expires=case.hard,
        )
        # An independent, fixed-cost delegated Goal has one unit left in
        # its physical financial ledger and enough compute for both orders.
        source = json.loads(case.grant.read_text())["terms"]
        task = {key: source[key] for key in delivery._TASK}
        case.grant = grants.delegate(
            case.grant,
            case.place,
            limits=dict(financial=[30, 20, 10], compute=[1000, 0, 100]),
            tasks={
                "SYN-2": task,
                "SYN-3": dict(
                    task, binding=binding, workspace_id="other", cwd=str(other)
                ),
            },
        )
        placement = json.loads(place.read_text())
        placement.pop("expires_at")
        place.write_text(
            json.dumps(
                dict(
                    placement,
                    cwd=str(other),
                    workspace_id="other",
                    delivery_id=case.grant.stem,
                )
            )
        )
        save = dispatch._save
        admissions = []

        def race(project, goal, state, phase, **kwargs):
            if phase == "placing" and kwargs.get("pins"):
                admissions.append(goal)
                if goal == case.root:
                    # Both calls are in flight. Complete the competing CAS
                    # after the outer admission checks and before its CAS.
                    self.assertEqual(
                        h.deliver(job, place, binding=binding)["status"], "accepted"
                    )
                    self.assertEqual(case.charges(), 1)
                    save(project, goal, state, phase, **kwargs)
                    raise Committed()
            return save(project, goal, state, phase, **kwargs)

        held = None
        with patch.object(dispatch, "_save", race):
            try:
                case.deliver()
            except delivery.Hold as error:
                held = str(error)
            except Committed:
                pass
        self.assertEqual(admissions, [case.root, "second"])
        rows = self.ledger(h)
        self.assertEqual(len(rows), 1, "two committed debits spent the final unit")
        self.assertEqual(rows[0][:2], ("second", "accepted"))
        self.assertIn("financial_exhausted", held or "")

"""Independently witnessed squash on a moving mainline, using disposable Git histories."""
import json
import shutil
from unittest.mock import patch

import test_fleet_install_descendant as releases
import test_fleet_outcomes as fixtures
from kontor_fleet import outcome, publication

case = fixtures.case
TRACKED = "refs/remotes/origin/staging"


def _squash(h, revision):
    other = h.root / "staging"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(other), h.original_commit)

    def advance(name):
        (other / name).write_text(name)
        h.git_at(other, "add", name)
        h.git_at(other, "commit", "-m", name)
        return h.git_at(other, "rev-parse", "HEAD")

    parent = advance("unrelated-base")
    h.git_at(other, "merge", "--squash", revision)
    h.git_at(other, "commit", "-m", "Reviewed change")
    merged = h.git_at(other, "rev-parse", "HEAD")
    tip = advance("unrelated-later")
    tree = h.git_at(other, "rev-parse", merged + "^{tree}")
    assert tree != h.git_at(other, "rev-parse", revision + "^{tree}")
    return parent, merged, tree, tip


def _target_branch(h, name="staging"):
    other = h.root / name
    h.git_at(h.cwd, "worktree", "add", "--detach", str(other), h.original_commit)

    def advance(filename):
        (other / filename).write_text(filename)
        h.git_at(other, "add", filename)
        h.git_at(other, "commit", "-m", filename)
        return h.git_at(other, "rev-parse", "HEAD")

    return other, advance


def _squash_at(h, other, revision):
    h.git_at(other, "merge", "--squash", revision)
    h.git_at(other, "commit", "-m", "Reviewed change")
    return h.git_at(other, "rev-parse", "HEAD")


class _History:
    """Small disposable histories built in one detached worktree."""

    def __init__(self, h, name, baseline, *, anchor=None):
        self.h = h
        self.root = h.root / name
        h.git_at(anchor or h.cwd, "worktree", "add", "--detach", str(self.root), baseline)

    def checkout(self, commit):
        h = self.h
        h.git_at(self.root, "checkout", "-q", "--force", "--detach", commit)
        h.git_at(self.root, "clean", "-qfd")

    def commit(self, parent, message, *, extra=(), **files):
        h = self.h
        self.checkout(parent)
        for name, content in files.items():
            path = self.root / name
            if content is None:
                path.unlink()
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
        h.git_at(self.root, "add", "-A")
        tree = h.git_at(self.root, "write-tree")
        parents = ["-p", parent]
        for other in extra:
            parents += ["-p", other]
        return h.git_at(self.root, "commit-tree", tree, *parents, "-m", message)

    def merge(self, parent, other, message="merge"):
        h = self.h
        self.checkout(parent)
        h.git_at(self.root, "merge", "-q", "--no-ff", "--no-edit", "-m", message, other)
        return h.git_at(self.root, "rev-parse", "HEAD")

    def squash(self, parent, revision, message="squash", **edits):
        h = self.h
        self.checkout(parent)
        h.git_at(self.root, "merge", "--squash", revision)
        for name, content in edits.items():
            path = self.root / name
            if content is None:
                path.unlink()
            else:
                path.write_text(content)
        h.git_at(self.root, "add", "-A")
        h.git_at(self.root, "commit", "-qm", message)
        return h.git_at(self.root, "rev-parse", "HEAD")


def _tree(h, commit):
    return h.git_at(h.cwd, "rev-parse", commit + "^{tree}")


def _merge_outcome(case, revision, baseline, merged, tree, *, merged_tree=None, tip=None):
    h = case.h
    scope = "scope"
    observed = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree)
    if merged_tree is not None:
        observed["merged_tree"] = merged_tree
    h.git_at(h.cwd, "update-ref", TRACKED, merged if tip is None else tip)
    qa = dict(answer="Outcome scope: " + scope + "\nPASS", assignment="qa",
              revision=revision, digest="a" * 64)
    aud = dict(answer="Outcome evidence: " + json.dumps(observed) + "\nPASS",
               assignment="aud", revision=revision, digest="b" * 64)
    record = dict(terms=dict(project=h.project,
                             tasks={"SYN-2": dict(cwd=str(h.cwd), baseline=baseline)}))
    goal = dict(result="Merge the reviewed change to staging.",
                outcomes={"SYN-2": dict(kind="merge", scope=scope, branch="staging", implicit=False)})
    done, waiting, repeat = outcome.compare(case.watch, goal, record,
                                            {"SYN-2": dict(QA=qa, AUD=aud)})
    assert bool(done) != bool(waiting) and set(waiting) == set(repeat)
    return bool(done)


def test_audited_squash_onto_advanced_main(case):
    case.begin(result="Merge the reviewed change to staging.", merge=True)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="staging")})
    assert case.plan(order)["status"] == "active"
    case.case.start()
    case.suite.settle(case.case.root, 0)
    h = case.h
    revision = case.suite.commit
    _, merged, actual, tip = _squash(h, revision)
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    observed = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree, merged_tree=actual)
    h.git_at(h.cwd, "update-ref", TRACKED, tip)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(observed) + "\nPASS")
    assert case.finish(qa, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == revision and facts["merged"] == merged
    assert facts["tree"] == tree and facts["merged_tree"] == actual


def test_audited_install_from_advanced_squash(case):
    current, initial = fixtures.setup_release(case)
    source, scope = initial["revision"], initial["scope"]
    _, merged, actual, installed = _squash(case.h, source)
    data = releases._observe(case.h, current, installed, scope)
    data.update(merged=merged, merged_tree=actual, reviewed_revision=source, reviewed_tree=initial["tree"])
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(data) + "\nPASS")
    with patch.object(publication, "_running_plugin", return_value=current):
        assert case.finish(qa, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == source and facts["reviewed_tree"] == initial["tree"]
    assert facts["merged"] == merged and facts["merged_tree"] == actual
    assert facts["installed_revision"] == installed and facts["tree"] == data["tree"]
    assert facts["artifact"] == data["artifact"]


def test_squash_requires_exact_delta_and_witness(case):
    current, initial = fixtures.setup_release(case)
    h, source, scope = case.h, initial["revision"], initial["scope"]
    parent, merged, tree, tip = _squash(h, source)
    task = "SYN-2"
    record = dict(terms=dict(project=h.project, tasks={task: dict(cwd=str(h.cwd), baseline=h.original_commit)}))
    goal = dict(result=fixtures.REQUEST, outcomes={task: dict(fixtures.INSTALL, scope=scope, implicit=False)})

    def check(target, claim, *, audited=True, kind="install"):
        qa = dict(answer="Outcome scope: " + scope + "\nPASS", assignment="qa", revision=source, digest="a"*64)
        if kind == "merge":
            h.git_at(h.cwd, "update-ref", TRACKED, target)
            goal["outcomes"][task] = dict(kind=kind, scope=scope, branch="staging", implicit=False)
            data = dict(scope=scope, revision=source, tree=initial["tree"], branch="staging")
        else:
            data = releases._observe(h, current, target, scope)
        evidence = "Outcome evidence: " + json.dumps(dict(data, **claim)) + "\nPASS"
        reviews = dict(QA=qa)
        if audited:
            reviews["AUD"] = dict(answer=evidence, assignment="aud", revision=source, digest="b"*64)
        else:
            qa["answer"] = "Outcome scope: " + scope + "\n" + evidence
        with patch.object(publication, "_running_plugin", return_value=current):
            done, waiting, repeat = outcome.compare(case.watch, goal, record, {task: reviews})
        assert bool(done) != bool(waiting) and set(waiting) == set(repeat)
        return bool(done)

    witness = dict(merged=merged, merged_tree=tree, reviewed_revision=source, reviewed_tree=initial["tree"])
    assert check(merged, witness) and check(tip, witness)
    assert not check(tip, {}) and not check(tip, witness, audited=False)
    for k in witness:
        assert not check(tip, {key: v for key, v in witness.items() if key != k})
        assert not check(tip, dict(witness, **{k: "f"*40}))
    assert not check(tip, dict(witness, scope="wrong"))
    assert not check(tip, dict(witness, artifact="0"*64))
    assert not check(tip, dict(witness, journeys={}))
    exact = h.git_at(h.cwd, "commit-tree", initial["tree"], "-p", h.original_commit, "-m", "Squash")
    exact_proof = dict(witness, merged=exact, merged_tree=initial["tree"])
    assert check(exact, exact_proof)
    assert not check(exact, witness)  # Right plugin bytes, wrong lineage.
    assert not check(exact, exact_proof, audited=False)
    assert not check(tip, dict(merged=merged), kind="merge")
    assert not check(tip, dict(merged=merged, merged_tree=tree), kind="merge", audited=False)
    assert check(tip, dict(merged=merged, merged_tree=tree), kind="merge")
    # An unrelated history, a second parent, or extra changes in the
    # alleged squash must fail even when the installer still matches.
    foreign = h.git_at(h.cwd, "commit-tree", parent + "^{tree}", "-m", "Foreign")
    for bad_tree, parents in ((tree, ["-p", foreign]), (tree, ["-p", parent, "-p", source]),
                              (h.git_at(h.cwd, "rev-parse", tip + "^{tree}"), ["-p", parent])):
        forged = h.git_at(h.cwd, "commit-tree", bad_tree, *parents, "-m", "Unsupported claim")
        assert not check(forged, dict(merged=forged, merged_tree=bad_tree), kind="merge")
    revert = h.git_at(h.cwd, "commit-tree", parent + "^{tree}", "-p", tip, "-m", "Removed")
    assert not check(revert, dict(merged=merged, merged_tree=tree), kind="merge")


def test_merge_outcome_after_branch_update_needs_witness(case):
    case.begin(result="Merge the reviewed change to staging.", merge=True)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="staging")})
    assert case.plan(order)["status"] == "active"
    case.case.start()
    h = case.h
    other, advance = _target_branch(h)
    first = advance("target-work.txt")
    h.git_at(h.cwd, "merge", "-q", "--no-edit", first)
    case.suite.settle(case.case.root, 0)
    revision = case.suite.commit
    tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    advance("target-later.txt")
    merged = _squash_at(h, other, revision)
    tip = advance("after-squash.txt")
    merged_tree = h.git_at(h.cwd, "rev-parse", merged + "^{tree}")
    assert merged_tree != tree
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    h.git_at(h.cwd, "update-ref", TRACKED, tip)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    bare = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree)
    aud_bare = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(bare) + "\nPASS")
    assert case.finish(qa, aud_bare)["status"] == "checking"
    assert not case.goal().get("proven")
    observed = dict(bare, merged_tree=merged_tree)
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(observed) + "\nPASS")
    assert case.finish(qa, aud_bare, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == revision and facts["merged"] == merged
    assert facts["tree"] == tree and facts["merged_tree"] == merged_tree


def test_install_outcome_after_branch_update(case):
    case.begin(result=fixtures.REQUEST, merge=True, release="this Mac")
    assert case.plan(dict(case.order, outcomes={"SYN-2": dict(fixtures.INSTALL)}))["status"] == "active"
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    case.case.start()
    h = case.h
    other, advance = _target_branch(h)
    first = advance("target-work.txt")
    h.git_at(h.cwd, "merge", "-q", "--no-edit", first)
    plugin = h.cwd / "apps/paseo-plugin"
    (plugin / "scripts").mkdir(parents=True)
    h.commit_file("apps/paseo-plugin/scripts/install.mjs", "// fixture installer")
    case.suite.settle(case.case.root, 0)
    source = case.suite.commit
    reviewed_tree = h.git_at(h.cwd, "rev-parse", source + "^{tree}")
    current = h.root / "installed/apps/paseo-plugin"
    shutil.copytree(plugin, current)
    advance("target-later.txt")
    merged = _squash_at(h, other, source)
    merged_tree = h.git_at(h.cwd, "rev-parse", merged + "^{tree}")
    installed = advance("after-squash.txt")
    data = releases._observe(h, current, installed, scope)
    data.update(merged=merged, merged_tree=merged_tree,
                reviewed_revision=source, reviewed_tree=reviewed_tree)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(data) + "\nPASS")
    with patch.object(publication, "_running_plugin", return_value=current):
        assert case.finish(qa, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == source and facts["reviewed_tree"] == reviewed_tree
    assert facts["merged"] == merged and facts["merged_tree"] == merged_tree
    assert facts["installed_revision"] == installed and facts["tree"] == data["tree"]
    assert facts["artifact"] == data["artifact"]


def test_exact_squash_at_merge_base_needs_no_witness(case):
    case.begin(result="Merge the reviewed change to staging.", merge=True)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="staging")})
    assert case.plan(order)["status"] == "active"
    case.case.start()
    h = case.h
    other, advance = _target_branch(h)
    base = advance("target-work.txt")
    h.git_at(h.cwd, "merge", "-q", "--no-edit", base)
    case.suite.settle(case.case.root, 0)
    revision = case.suite.commit
    tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    merged = h.git_at(h.cwd, "commit-tree", tree, "-p", base, "-m", "Exact squash")
    assert merged != revision
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    observed = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree)
    h.git_at(h.cwd, "update-ref", TRACKED, merged)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(observed) + "\nPASS")
    assert case.finish(qa, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == revision and facts["merged"] == merged
    assert "merged_tree" not in facts


def test_branch_update_squash_must_match_delivered_delta(case):
    h = case.h
    baseline = h.original_commit
    task = "SYN-2"
    scope = "scope"
    other, advance = _target_branch(h, "target-held")
    first = advance("target-work.txt")
    h.git_at(h.cwd, "merge", "-q", "--no-edit", first)
    h.commit_file("ticket-a.txt", "a")
    revision = h.commit_file("ticket-b.txt", "b")
    reviewed_tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    parent = advance("target-later.txt")

    def accepted(merged, merged_tree, *, include_witness=True,
                 revision=revision, reviewed_tree=reviewed_tree, baseline=baseline):
        observed = dict(scope=scope, branch="staging", revision=revision,
                        tree=reviewed_tree, merged=merged)
        if include_witness:
            observed["merged_tree"] = merged_tree
        h.git_at(h.cwd, "update-ref", TRACKED, merged)
        qa = dict(answer="Outcome scope: " + scope + "\nPASS", assignment="qa",
                  revision=revision, digest="a" * 64)
        aud = dict(answer="Outcome evidence: " + json.dumps(observed) + "\nPASS",
                   assignment="aud", revision=revision, digest="b" * 64)
        record = dict(terms=dict(project=h.project,
                                 tasks={task: dict(cwd=str(h.cwd), baseline=baseline)}))
        goal = dict(result="Merge the reviewed change to staging.",
                    outcomes={task: dict(kind="merge", scope=scope, branch="staging", implicit=False)})
        done, waiting, repeat = outcome.compare(case.watch, goal, record,
                                                {task: dict(QA=qa, AUD=aud)})
        assert bool(done) != bool(waiting) and set(waiting) == set(repeat)
        return bool(done)

    def candidate(edit=None):
        h.git_at(other, "reset", "--hard", parent)
        h.git_at(other, "clean", "-qfd")
        h.git_at(other, "merge", "--squash", revision)
        if edit is not None:
            edit()
        h.git_at(other, "commit", "-m", "Candidate squash")
        oid = h.git_at(other, "rev-parse", "HEAD")
        return oid, h.git_at(other, "rev-parse", oid + "^{tree}")

    good, good_tree = candidate()
    assert good_tree != reviewed_tree
    assert accepted(good, good_tree)
    assert not accepted(good, good_tree, include_witness=False)

    def drop_ticket():
        h.git_at(other, "rm", "-q", "-f", "ticket-b.txt")

    def add_extra():
        (other / "extra.txt").write_text("extra")
        h.git_at(other, "add", "extra.txt")

    def change_target_work():
        (other / "target-work.txt").write_text("changed target work")
        h.git_at(other, "add", "target-work.txt")

    for edit in (drop_ticket, add_extra, change_target_work):
        bad, bad_tree = candidate(edit)
        assert not accepted(bad, bad_tree)

    side = h.root / "side-from-root"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(side), baseline)
    (side / "side.txt").write_text("side")
    h.git_at(side, "add", "side.txt")
    h.git_at(side, "commit", "-m", "Side work")
    h.git_at(side, "merge", "--squash", revision)
    h.git_at(side, "commit", "-m", "Squash outside baseline")
    outside = h.git_at(side, "rev-parse", "HEAD")
    outside_tree = h.git_at(side, "rev-parse", outside + "^{tree}")
    assert not accepted(outside, outside_tree, baseline=first)

    left = h.root / "multi-left"
    right = h.root / "multi-right"
    for work, name in ((left, "b.txt"), (right, "c.txt")):
        h.git_at(h.cwd, "worktree", "add", "--detach", str(work), baseline)
        (work / name).write_text(name)
        h.git_at(work, "add", name)
        h.git_at(work, "commit", "-m", name)
    b = h.git_at(left, "rev-parse", "HEAD")
    c = h.git_at(right, "rev-parse", "HEAD")
    tb = h.git_at(h.cwd, "rev-parse", b + "^{tree}")
    ta = h.git_at(h.cwd, "rev-parse", baseline + "^{tree}")
    m1 = h.git_at(h.cwd, "commit-tree", tb, "-p", b, "-p", c, "-m", "First merge")
    m2 = h.git_at(h.cwd, "commit-tree", ta, "-p", c, "-p", b, "-m", "Second merge")
    assert sorted(h.git_at(h.cwd, "merge-base", "--all", m1, m2).split()) == sorted([b, c])
    crossed = h.git_at(h.cwd, "commit-tree", tb, "-p", m2, "-m", "Squash over crossed bases")
    assert not accepted(crossed, tb, revision=m1, reviewed_tree=tb)


def test_several_merge_bases_hold_even_with_witness(case):
    h = case.h
    baseline = h.original_commit
    tree = h.git_at(h.cwd, "rev-parse", baseline + "^{tree}")
    b = h.git_at(h.cwd, "commit-tree", tree, "-p", baseline, "-m", "b")
    c = h.git_at(h.cwd, "commit-tree", tree, "-p", baseline, "-m", "c")
    assert b != c
    m1 = h.git_at(h.cwd, "commit-tree", tree, "-p", b, "-p", c, "-m", "first")
    m2 = h.git_at(h.cwd, "commit-tree", tree, "-p", c, "-p", b, "-m", "second")
    assert sorted(h.git_at(h.cwd, "merge-base", "--all", m1, m2).split()) == sorted([b, c])
    ticket = h.root / "ticket-multi"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(ticket), m1)
    (ticket / "ticket.txt").write_text("ticket")
    h.git_at(ticket, "add", "ticket.txt")
    h.git_at(ticket, "commit", "-m", "Ticket change")
    revision = h.git_at(ticket, "rev-parse", "HEAD")
    reviewed_tree = h.git_at(ticket, "rev-parse", revision + "^{tree}")
    squash = h.git_at(h.cwd, "commit-tree", reviewed_tree, "-p", m2, "-m", "Squash")
    assert not _merge_outcome(case, revision, baseline, squash, reviewed_tree,
                              merged_tree=reviewed_tree)


def test_witness_still_requires_parent_at_merge_base(case):
    h = case.h
    baseline = h.original_commit
    _, advance = _target_branch(h, "target-witness")
    base = advance("target-work.txt")
    h.git_at(h.cwd, "merge", "-q", "--no-edit", base)
    revision = h.commit_file("ticket.txt", "ticket")
    reviewed_tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    empty = h.git_at(h.cwd, "commit-tree",
                     h.git_at(h.cwd, "rev-parse", base + "^{tree}"),
                     "-p", base, "-m", "Empty advance")
    assert h.git_at(h.cwd, "merge-base", "--all", revision, empty).split() == [base]
    squash = h.git_at(h.cwd, "commit-tree", reviewed_tree, "-p", empty, "-m", "Exact squash")
    assert not _merge_outcome(case, revision, baseline, squash, reviewed_tree)
    assert _merge_outcome(case, revision, baseline, squash, reviewed_tree,
                          merged_tree=reviewed_tree)


def test_partial_delivery_rollback_and_reapply(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "partial", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    s1 = hist.squash(baseline, t1, "S1 landed")
    update = hist.merge(t1, s1, "branch update")
    revision = hist.commit(update, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(s1, "rollback a", **{"a.txt": None})
    lost = hist.squash(rolled, revision, "H1 squash")
    assert not _merge_outcome(case, revision, baseline, lost, _tree(h, revision),
                              merged_tree=_tree(h, lost))
    reapplied = hist.squash(rolled, revision, "C2 squash", **{"a.txt": "a1"})
    assert _merge_outcome(case, revision, baseline, reapplied, _tree(h, revision),
                          merged_tree=_tree(h, reapplied))
    extra = hist.squash(rolled, revision, "H5 squash", **{"a.txt": "a1", "e.txt": "e"})
    assert not _merge_outcome(case, revision, baseline, extra, _tree(h, revision),
                              merged_tree=_tree(h, extra))

    t1c = hist.commit(baseline, "T1c", **{"a.txt": "a1", "c.txt": "c1"})
    s1c = hist.squash(baseline, t1c, "S1c landed")
    update_c = hist.merge(t1c, s1c, "branch update c")
    revision_c = hist.commit(update_c, "T2c changes a", **{"a.txt": "a2"})
    rolled_c = hist.commit(s1c, "rollback c a", **{"a.txt": None})
    final_c = hist.commit(rolled_c, "C3 squash", **{"a.txt": "a2"})
    assert _merge_outcome(case, revision_c, baseline, final_c, _tree(h, revision_c),
                          merged_tree=_tree(h, final_c))


def test_landed_ticket_paths_survive_squash_and_tip(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "landed", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    s1 = hist.squash(baseline, t1, "S1 landed")
    update = hist.merge(t1, s1, "branch update")
    revision = hist.commit(update, "T2 add b", **{"b.txt": "b1"})
    intact = hist.squash(s1, revision, "H3 intact")
    assert _tree(h, intact) == _tree(h, revision)
    later_ok = hist.commit(intact, "later unrelated", **{"other.txt": "o"})
    assert _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                          merged_tree=_tree(h, intact), tip=later_ok)
    deleted = hist.commit(intact, "tip deletes a", **{"a.txt": None})
    overwritten = hist.commit(intact, "tip overwrites a", **{"a.txt": "a0"})
    for tip in (deleted, overwritten):
        assert not _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                                  merged_tree=_tree(h, intact), tip=tip)
        assert not _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                                  tip=tip)

    ordinary = hist.merge(baseline, t1, "ordinary target merge")
    rolled_ordinary = hist.commit(ordinary, "rollback a", **{"a.txt": None})
    revision_h2 = hist.commit(t1, "H2 T2", **{"b.txt": "b1"})
    lost_h2 = hist.squash(rolled_ordinary, revision_h2, "H2 squash")
    assert not _merge_outcome(case, revision_h2, baseline, lost_h2, _tree(h, revision_h2),
                              merged_tree=_tree(h, lost_h2))

    t1_h4 = hist.commit(baseline, "H4 T1", **{"a.txt": "a1"})
    revision_h4 = hist.commit(t1_h4, "H4 T2", **{"b.txt": "b1"})
    changed_target = hist.commit(t1_h4, "target changes a", **{"a.txt": "a0"})
    lost_h4 = hist.squash(changed_target, revision_h4, "H4 squash")
    assert not _merge_outcome(case, revision_h4, baseline, lost_h4, _tree(h, revision_h4),
                              merged_tree=_tree(h, lost_h4))

    t1_h6 = hist.commit(baseline, "H6 T1", **{"a.txt": "a1"})
    target_own = hist.commit(baseline, "target own file", **{"target.txt": "t1"})
    update_h6 = hist.merge(t1_h6, target_own, "H6 branch update")
    revision_h6 = hist.commit(update_h6, "H6 T2", **{"b.txt": "b1"})
    rolled_own = hist.commit(target_own, "target rolls back own", **{"target.txt": None})
    restored = hist.squash(rolled_own, revision_h6, "H6 squash", **{"target.txt": "t1"})
    assert not _merge_outcome(case, revision_h6, baseline, restored, _tree(h, revision_h6),
                              merged_tree=_tree(h, restored))
    kept = hist.squash(rolled_own, revision_h6, "C5 squash")
    assert _merge_outcome(case, revision_h6, baseline, kept, _tree(h, revision_h6),
                          merged_tree=_tree(h, kept))

    ticket_h7 = hist.commit(baseline, "H7 ticket", **{"base.txt": "ticket\n", "ticket.txt": "t1"})
    target_h7 = hist.commit(baseline, "H7 target", **{"base.txt": "target\n"})
    resolved = hist.commit(ticket_h7, "H7 resolved", extra=[target_h7],
                           **{"base.txt": "resolved\n"})
    lost_h7 = hist.squash(target_h7, resolved, "H7 squash", **{"base.txt": "target\n"})
    assert not _merge_outcome(case, resolved, baseline, lost_h7, _tree(h, resolved),
                              merged_tree=_tree(h, lost_h7))


def test_rebased_ticket_and_side_history(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "rebased", baseline)
    target_first = hist.commit(baseline, "target first", **{"t.txt": "t1"})
    ticket = hist.commit(target_first, "ticket on top", **{"z.txt": "z1"})
    newer = hist.commit(target_first, "newer target other files", **{"n.txt": "n1"})
    good = hist.squash(newer, ticket, "C4 squash")
    assert _merge_outcome(case, ticket, baseline, good, _tree(h, ticket),
                          merged_tree=_tree(h, good))
    changed = hist.commit(target_first, "target edits lower file", **{"t.txt": "t2"})
    bad = hist.squash(changed, ticket, "rebased held")
    assert not _merge_outcome(case, ticket, baseline, bad, _tree(h, ticket),
                              merged_tree=_tree(h, bad))

    side1 = hist.commit(baseline, "side adds newline path", **{"line\nbreak.txt": "side"})
    side2 = hist.commit(side1, "side removes newline path", **{"line\nbreak.txt": None})
    target_base = hist.commit(baseline, "target base z", **{"z.txt": "z1"})
    ticket_first = hist.commit(target_base, "ticket t", **{"t.txt": "t1"})
    branch = hist.merge(ticket_first, side2, "merge side history")
    target_path = hist.commit(target_base, "target newline path", **{"line\nbreak.txt": "target"})
    side_bad = hist.squash(target_path, branch, "side squash")
    assert not _merge_outcome(case, branch, baseline, side_bad, _tree(h, branch),
                              merged_tree=_tree(h, side_bad))


def test_install_partial_rollback_at_tip_is_held(case):
    h = case.h
    baseline = h.original_commit
    scope = "scope"
    hist = _History(h, "install-h3", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    s1 = hist.squash(baseline, t1, "S1 landed")
    update = hist.merge(t1, s1, "branch update")
    source = hist.commit(update, "T2 plugin", **{
        "apps/paseo-plugin/scripts/install.mjs": "// fixture installer",
        "b.txt": "b1"})
    reviewed_tree = _tree(h, source)
    intact = hist.squash(s1, source, "H3 squash")
    installed = hist.commit(intact, "tip rolls back a", **{"a.txt": None})
    assert _tree(h, intact) == reviewed_tree
    current = h.root / "installed/apps/paseo-plugin"
    (current / "scripts").mkdir(parents=True)
    (current / "scripts/install.mjs").write_text("// fixture installer")
    data = releases._observe(h, current, installed, scope)
    data.update(merged=intact, merged_tree=_tree(h, intact),
                reviewed_revision=source, reviewed_tree=reviewed_tree)
    task = "SYN-2"
    record = dict(terms=dict(project=h.project,
                             tasks={task: dict(cwd=str(h.cwd), baseline=baseline)}))
    goal = dict(result=fixtures.REQUEST,
                outcomes={task: dict(fixtures.INSTALL, scope=scope, implicit=False)})
    qa = dict(answer="Outcome scope: " + scope + "\nPASS", assignment="qa",
              revision=source, digest="a" * 64)
    aud = dict(answer="Outcome evidence: " + json.dumps(data) + "\nPASS",
               assignment="aud", revision=source, digest="b" * 64)
    with patch.object(publication, "_running_plugin", return_value=current):
        done, waiting, repeat = outcome.compare(case.watch, goal, record,
                                                {task: dict(QA=qa, AUD=aud)})
    assert not done and waiting and set(waiting) == set(repeat) == {task}


def test_squash_without_branch_update_keeps_every_delivered_file(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "dropped", baseline)
    revision = hist.commit(baseline, "ticket", **{"a.txt": "a1", "b.txt": "b1"})
    target = hist.commit(baseline, "unrelated target change", **{"other.txt": "o"})
    dropped = hist.squash(target, revision, "squash without b", **{"b.txt": None})
    assert not _merge_outcome(case, revision, baseline, dropped, _tree(h, revision),
                              merged_tree=_tree(h, dropped))
    complete = hist.squash(target, revision, "complete squash")
    assert _merge_outcome(case, revision, baseline, complete, _tree(h, revision),
                          merged_tree=_tree(h, complete))


def test_m1_merge_landing_rolled_back_before_squash_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m1", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    landed = hist.merge(baseline, t1, "target lands T1 by merge")
    revision = hist.commit(landed, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(landed, "rollback a", **{"a.txt": None})
    lost = hist.squash(rolled, revision, "M1 squash")
    assert not _merge_outcome(case, revision, baseline, lost, _tree(h, revision),
                              merged_tree=_tree(h, lost))


def test_k1_merge_landing_intact_in_squash_and_tip_is_confirmed(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "k1", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    landed = hist.merge(baseline, t1, "target lands T1 by merge")
    revision = hist.commit(landed, "T2 add b", **{"b.txt": "b1"})
    intact = hist.squash(landed, revision, "K1 squash")
    assert _tree(h, intact) == _tree(h, revision)
    tip = hist.commit(intact, "later unrelated", **{"other.txt": "o"})
    assert _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                          merged_tree=_tree(h, intact), tip=tip)


def test_k2_complete_reapplication_after_merge_landing_is_confirmed(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "k2", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    landed = hist.merge(baseline, t1, "target lands T1 by merge")
    revision = hist.commit(landed, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(landed, "rollback a", **{"a.txt": None})
    reapplied = hist.squash(rolled, revision, "K2 squash", **{"a.txt": "a1"})
    assert _tree(h, reapplied) == _tree(h, revision)
    assert _merge_outcome(case, revision, baseline, reapplied, _tree(h, revision),
                          merged_tree=_tree(h, reapplied))


def test_m2_merge_landing_intact_then_tip_rolls_back_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m2", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    landed = hist.merge(baseline, t1, "target lands T1 by merge")
    revision = hist.commit(landed, "T2 add b", **{"b.txt": "b1"})
    intact = hist.squash(landed, revision, "M2 squash")
    tip = hist.commit(intact, "tip rolls back a", **{"a.txt": None})
    assert not _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                              merged_tree=_tree(h, intact), tip=tip)
    assert not _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                              tip=tip)


def test_m3_side_branch_part_in_merge_landing_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m3", baseline)
    side = hist.commit(baseline, "side adds a", **{"a.txt": "a1"})
    ticket_merge = hist.merge(baseline, side, "ticket merges side branch")
    landed = hist.merge(baseline, ticket_merge, "target lands ticket merge")
    revision = hist.commit(landed, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(landed, "rollback a", **{"a.txt": None})
    lost = hist.squash(rolled, revision, "M3 squash")
    assert not _merge_outcome(case, revision, baseline, lost, _tree(h, revision),
                              merged_tree=_tree(h, lost))


def test_m4_target_side_update_merge_landing_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m4", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    target_own = hist.commit(baseline, "target own file", **{"x.txt": "x1"})
    landed = hist.merge(target_own, t1, "target merges ticket")
    revision = hist.commit(landed, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(landed, "rollback a", **{"a.txt": None})
    lost = hist.squash(rolled, revision, "M4 squash")
    assert not _merge_outcome(case, revision, baseline, lost, _tree(h, revision),
                              merged_tree=_tree(h, lost))


def test_m5_undo_of_squash_landed_part_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m5", baseline)
    t1 = hist.commit(baseline, "T1 adds a", **{"a.txt": "a1"})
    landed = hist.squash(baseline, t1, "T1 landed as squash")
    revision = hist.commit(t1, "T2 removes a adds b", **{"a.txt": None, "b.txt": "b1"})
    squash = hist.squash(landed, revision, "M5 squash")
    assert not _merge_outcome(case, revision, baseline, squash, _tree(h, revision),
                              merged_tree=_tree(h, squash))


def test_k3_other_ticket_brought_by_target_merge_is_not_protected(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "k3", baseline)
    other = hist.commit(baseline, "other ticket", **{"other.txt": "o1"})
    landed_other = hist.merge(baseline, other, "other ticket lands")
    ticket = hist.commit(baseline, "this ticket", **{"mine.txt": "m1"})
    revision = hist.merge(ticket, landed_other, "ticket merges target")
    target = hist.commit(landed_other, "target changes other file", **{"other.txt": "o2"})
    squash = hist.squash(target, revision, "K3 squash")
    assert _merge_outcome(case, revision, baseline, squash, _tree(h, revision),
                          merged_tree=_tree(h, squash))


def test_m6_side_branch_landed_on_target_and_rolled_back_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m6", baseline)
    side = hist.commit(baseline, "side branch A", **{"a.txt": "a1"})
    ticket_side = hist.merge(baseline, side, "ticket merges side A")
    landed_side = hist.merge(baseline, side, "target lands side A")
    update = hist.merge(ticket_side, landed_side, "ticket merges target")
    revision = hist.commit(update, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(landed_side, "rollback A", **{"a.txt": None})
    lost = hist.squash(rolled, revision, "M6 squash")
    assert not _merge_outcome(case, revision, baseline, lost, _tree(h, revision),
                              merged_tree=_tree(h, lost))


def test_m7_side_branch_landed_intact_then_tip_removes_it_without_witness(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m7", baseline)
    side = hist.commit(baseline, "side branch A", **{"a.txt": "a1"})
    ticket_side = hist.merge(baseline, side, "ticket merges side A")
    landed_side = hist.merge(baseline, side, "target lands side A")
    update = hist.merge(ticket_side, landed_side, "ticket merges target")
    revision = hist.commit(update, "T2 add b", **{"b.txt": "b1"})
    intact = hist.squash(landed_side, revision, "M7 squash")
    tip = hist.commit(intact, "tip removes A", **{"a.txt": None})
    assert not _merge_outcome(case, revision, baseline, intact, _tree(h, revision),
                              tip=tip)


def test_k4_updated_ticket_landed_and_other_ticket_file_changes_is_confirmed(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "k4", baseline)
    other = hist.commit(baseline, "other ticket", **{"other.txt": "o1"})
    ticket = hist.commit(baseline, "ticket mine", **{"mine.txt": "m1"})
    updated = hist.merge(ticket, other, "ticket merges target")
    landed = hist.merge(other, updated, "target lands updated ticket")
    revision = hist.commit(updated, "further ticket part", **{"further.txt": "f1"})
    target = hist.commit(landed, "target changes other file", **{"other.txt": "o2"})
    squash = hist.squash(target, revision, "K4 squash")
    assert _merge_outcome(case, revision, baseline, squash, _tree(h, revision),
                          merged_tree=_tree(h, squash))


def test_m8_content_added_by_a_merge_commit_and_rolled_back_is_held(case):
    h = case.h
    baseline = h.original_commit
    hist = _History(h, "m8", baseline)
    t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
    other = hist.commit(baseline, "other ticket", **{"other.txt": "o1"})
    hist.merge(t1, other, "clean merge")
    (hist.root / "fixup.txt").write_text("only in the merge commit")
    h.git_at(hist.root, "add", "-A")
    h.git_at(hist.root, "commit", "-q", "--amend", "--no-edit")
    updated = h.git_at(hist.root, "rev-parse", "HEAD")
    landed = hist.merge(other, updated, "target lands the updated ticket")
    revision = hist.commit(updated, "T2 add b", **{"b.txt": "b1"})
    rolled = hist.commit(landed, "rollback fixup", **{"fixup.txt": None})
    lost = hist.squash(rolled, revision, "M8 squash")
    assert not _merge_outcome(case, revision, baseline, lost, _tree(h, revision),
                              merged_tree=_tree(h, lost))
    complete = hist.squash(landed, revision, "M8 complete squash")
    assert _merge_outcome(case, revision, baseline, complete, _tree(h, revision),
                          merged_tree=_tree(h, complete))

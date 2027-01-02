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


def _merge_outcome(case, revision, baseline, merged, tree, *, merged_tree=None):
    h = case.h
    scope = "scope"
    observed = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree)
    if merged_tree is not None:
        observed["merged_tree"] = merged_tree
    h.git_at(h.cwd, "update-ref", TRACKED, merged)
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

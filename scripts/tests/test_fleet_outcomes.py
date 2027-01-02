"""Scoped Goal completion checks using disposable checkouts, native reviews and release evidence."""
import hashlib
import json
import shutil
from unittest.mock import patch

import pytest

import test_fleet_lead_goal as goals
from kontor_fleet import lead_goal, publication


REQUEST = "Install the change on this Mac and verify the running plugin opens the new view."
INSTALL = dict(kind="install", destination="this Mac", journeys=["open-new-view"])


@pytest.fixture
def case():
    item = goals.LeadGoal()
    item.setUp()
    try:
        yield item
    finally:
        item.doCleanups()


def test_merge_only_plan_cannot_narrow_the_installation(case):
    case.begin(result=REQUEST, merge=True, release="this Mac")
    reply = case.plan(dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="master")}))
    assert reply.get("reason") == "outcome_narrowed"
    assert not case.records()
    project = case.plan(dict(case.order, outcomes={"SYN-2": INSTALL}))
    assert project["status"] == "active"
    assert project == case.plan(dict(case.order, outcomes={"SYN-2": INSTALL}))
    assert case.goal()["result"] == REQUEST
    assert case.goal()["outcomes"]["SYN-2"]["destination"] == "this Mac"
    assert case.plan(dict(case.order, outcomes={"SYN-2": dict(kind="review")}))["reason"] == "outcome_narrowed"


def setup_release(case, expected=INSTALL):
    case.begin(result=REQUEST, merge=True, release="this Mac")
    assert case.plan(dict(case.order, outcomes={"SYN-2": expected}))["status"] == "active"
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    case.case.start()
    h = case.h
    plugin = h.cwd / "apps/paseo-plugin"
    (plugin / "scripts").mkdir(parents=True)
    h.commit_file("apps/paseo-plugin/scripts/install.mjs", "// fixture installer")
    case.suite.settle(case.case.root, 0)
    commit = case.suite.commit
    tree = h.git_at(h.cwd, "rev-parse", commit + "^{tree}")
    current = h.root / "installed/apps/paseo-plugin"
    shutil.copytree(plugin, current)
    manifest = current.parents[1] / "RELEASE.json"
    blob = h.git_at(h.cwd, "rev-parse", commit + ":apps/paseo-plugin/scripts/install.mjs")
    manifest.write_text(json.dumps(dict(released=True, commit=commit, installed_content_commit=commit,
                                        plugin_tree=h.git_at(h.cwd, "rev-parse", commit + ":apps/paseo-plugin"),
                                        paths=1, installed_content_paths=[["scripts/install.mjs", blob]])))
    proof = dict(scope=scope, revision=commit, tree=tree, destination="this Mac",
                 running=dict(path=str(current), revision=commit, status="running"),
                 artifact=hashlib.sha256(manifest.read_bytes()).hexdigest(),
                 journeys={"open-new-view": dict(passed=True, observed="Opened the new view from the running plugin.")})
    return current, proof


def checked(case, role, answer):
    suite = case.suite
    proposal = suite.propose(role)
    assert case.goal()["result"] in proposal["assignment"]["brief"]
    assert case.goal()["outcomes"]["SYN-2"]["scope"] in proposal["assignment"]["brief"]
    job, place = suite.files(proposal)
    key = proposal["assignment"]["goal_id"]
    h = suite.h
    h.deliver(job, place, binding=proposal["binding"], excluded=("red",))
    h.world.process_requests()
    reviewer = h.state(key)["attempts"][-1]["agent_id"]
    terminal = h.terminal_event
    with patch.object(h, "terminal_event", side_effect=lambda worker, _: terminal(worker, answer)):
        suite.terminal(job, place, proposal["binding"], "PASS")
    h.record(key, outcome="verified", executor=reviewer,
             evidence=dict(role=role, revision=suite.commit, answer=answer, verdict="pass"))
    h.world.close_worker(reviewer)
    return h.root / (key + ".evidence.json")


def test_matching_running_plugin_and_observed_journey_finish_once(case):
    current, proof = setup_release(case)
    qa = checked(case, "QA", "Outcome scope: " + proof["scope"] + "\nPASS")
    missing = case.finish(qa)
    assert missing["status"] == "checking" and "release" in missing["action"].lower()
    assert not case.goal().get("proven")
    assert lead_goal.release_check(case.watch, "SYN-2", case.suite.commit, [str(qa)], "this Mac")["status"] == "verified"
    assert not case.goal().get("proven")
    aud = checked(case, "AUD", "Outcome evidence: " + json.dumps(proof) + "\nPASS")
    script = current / "scripts/install.mjs"
    installed = script.read_bytes()
    with patch.object(publication, "_running_plugin", return_value=current):
        script.write_text("// earlier version")
        for _ in range(2):
            pending = case.finish(qa, aud)
            assert pending["status"] == "checking"
            assert not case.goal().get("proven")
        script.write_bytes(installed)
        assert case.finish(qa, aud)["status"] == "checking"
        assert case.goal()["stale_observations"]
        proof["journeys"]["open-new-view"]["observed"] = "Reopened the new view after restoration."
        fresh = checked(case, "AUD", "Outcome evidence: " + json.dumps(proof) + "\nPASS")
        assert case.finish(qa, aud, fresh)["status"] == "done"
    assert case.goal()["proven"]
    assert case.goal()["delivered"]["SYN-2"]["revision"] == case.suite.commit
    assert case.case.charges() == 4


def test_an_exact_installed_tree_alone_cannot_prove_a_journey(case):
    current, proof = setup_release(case)
    proof["journeys"] = {}
    qa = checked(case, "QA", "Outcome scope: " + proof["scope"] + "\nOutcome evidence: " + json.dumps(proof) + "\nPASS")
    with patch.object(publication, "_running_plugin", return_value=current):
        assert case.finish(qa)["status"] == "checking"
    assert not case.goal().get("proven")


def test_external_observation_and_failed_tracker_retry_only_the_missing_projection(case):
    current, proof = setup_release(case, dict(INSTALL, tracker="Done"))
    proof.update(source="external", receipt="a" * 64)
    qa = checked(case, "QA", "Outcome scope: " + proof["scope"] + "\nPASS")
    aud = checked(case, "AUD", "Outcome evidence: " + json.dumps(proof) + "\nPASS")
    with patch.object(publication, "_running_plugin", return_value=current):
        waiting = case.finish(qa, aud)
        assert waiting["status"] == "checking" and "tracker update alone" in waiting["action"]
        saved = case.goal()
        assert saved["delivered"]["SYN-2"]["external"] == proof["receipt"]
        assert case.finish(qa, aud) == waiting
        assert case.goal() == saved
        assert case.case.charges() == 3
        confirmation = dict(scope=proof["scope"], task="SYN-2", revision=proof["revision"], status="Done")
        update = checked(case, "AUD", "Outcome projection: " + json.dumps(confirmation) + "\nPASS")
        assert case.finish(qa, update)["reason"] == "check_unproven"
        assert case.finish(qa, aud, update)["status"] == "done"
        assert case.goal()["delivered"]["SYN-2"]["tracker"] == "Done"
        assert case.goal()["delivered"]["SYN-2"]["evidence"] == saved["delivered"]["SYN-2"]["evidence"]
    assert case.case.charges() == 4


def test_disposable_configuration_override_and_project_recovery(tmp_path):
    """One workspace disappears. Its peer can still prove its own observation."""
    from copy import deepcopy
    from types import SimpleNamespace
    from kontor_fleet import direct, guidance, outcome

    original = tmp_path / "default"
    state = tmp_path / "operational-state"
    a, b = tmp_path / "alpha", tmp_path / "bravo"
    original.write_text(str(a))
    state.write_bytes(b"retained authority")
    snapshots = {p: p.read_bytes() for p in (original, state)}

    def configured(path):
        folder = path / "orchestration"
        folder.mkdir(parents=True)
        reference = "orchestration/fleet.yml"
        project = dict(key=path.name, resource_roots=dict(repo=str(path)), fleet=reference)
        (folder / "orchestration.yml").write_text(json.dumps(dict(schema_version=1, fleet=reference, project=project)))
        (folder / "fleet.yml").write_text("schema_version: 2\n")
        (folder / "tooling.yml").write_text("direct_delivery: {}\n")
        ident = guidance._config(path)[0]
        revision = hashlib.sha256(direct._fleet_bytes(path)).hexdigest()
        rows = {k: dict(project=ident, revision=revision, ready=True, active=True, activation=revision)
                for k in ("cli", "daemon", "fleet", "plugin")}
        before = dict(selection=hashlib.sha256(original.read_bytes()).hexdigest(),
                      state=hashlib.sha256(state.read_bytes()).hexdigest())
        return SimpleNamespace(_selected=lambda: path), ident, dict(components=rows, before=before, after=before.copy())

    one, two = configured(a), configured(b)
    offline = tmp_path / "offline"
    b.rename(offline)
    for _ in range(2):
        with pytest.raises((OSError, ValueError)):
            outcome._configuration(*two)
        outcome._configuration(*one)
    offline.rename(b)
    # Same policy bytes, different registered identity. Never borrow a healthy peer.
    with pytest.raises(ValueError):
        outcome._configuration(*two[:2], one[2])
    for key in ("cli", "daemon", "fleet", "plugin"):
        for field, value in (("ready", False), ("active", False), ("project", one[1]),
                             ("activation", "3" * 64), ("revision", "4" * 64)):
            changed = deepcopy(two[2])
            changed["components"][key][field] = value
            with pytest.raises(ValueError):
                outcome._configuration(*two[:2], changed)
    for field in ("selection", "state"):
        changed = deepcopy(two[2])
        changed["after"][field] = "5" * 64
        with pytest.raises(ValueError):
            outcome._configuration(*two[:2], changed)
    outcome._configuration(*two)
    assert snapshots == {p: p.read_bytes() for p in (original, state)}


def test_changed_task_quality_and_advice_do_not_replace_independent_scope(case):
    from kontor_fleet import outcome

    case.begin(result=REQUEST)
    terms = dict(case.terms, tasks={**case.terms["tasks"], **case.second_task()})
    checks = {"SYN-2": dict(plan="a" * 64), "SYN-3": dict(plan="b" * 64)}
    wanted = {"SYN-2": dict(kind="review"), "SYN-3": INSTALL}
    goal = case.goal()
    plans = outcome.plan(goal, terms, wanted, checks)
    changed = outcome.plan(goal, terms, wanted, dict.fromkeys(terms["tasks"], checks["SYN-3"]))
    assert changed["SYN-2"]["scope"] != plans["SYN-2"]["scope"]
    assert changed["SYN-3"] == plans["SYN-3"]
    with pytest.raises(ValueError):
        outcome.plan(goal, terms, dict.fromkeys(terms["tasks"], dict(kind="review")), checks)
    first = dict(revision="1" * 40, assignment="qa", answer="Outcome scope: " + plans["SYN-2"]["scope"])
    advice = dict(revision="2" * 40, assignment="464", answer="Outcome scope: " + plans["SYN-3"]["scope"])
    answers = {"SYN-2": dict(QA=first), "SYN-3": dict(advice=advice)}
    deliver, wait, repeat = outcome.compare(case.watch, dict(goal, outcomes=plans), dict(terms=terms), answers)
    assert set(deliver) == {"SYN-2"} and set(wait) == {"SYN-3"} and not repeat
    assert not case.goal().get("proven")


def test_configuration_activation_and_offline_restoration_without_second_order(case):
    from kontor_fleet import direct, guidance

    current, proof = setup_release(case, dict(INSTALL, configuration=True))
    pin = case.h.root
    project = guidance._config(pin)[0]
    revision = hashlib.sha256(direct._fleet_bytes(pin)).hexdigest()
    profile = dict(project=project, revision=revision, ready=True, active=True, activation=revision)
    before = dict(selection=guidance._hash(str(pin)), state=guidance._hash("unchanged"))
    proof["configuration"] = dict(before=before, after=before, components=dict.fromkeys(("cli", "daemon", "fleet", "plugin"), profile))
    qa = checked(case, "QA", "Outcome scope: " + proof["scope"] + "\nPASS")
    aud = checked(case, "AUD", "Outcome evidence: " + json.dumps(proof) + "\nPASS")
    selector = case.h.config / "orchestration.yml"
    offline = selector.rename(selector.with_suffix(".offline"))
    try:
        for _ in range(2):
            unavailable = case.finish(qa, aud)
            assert unavailable["reason"] == "configuration_unavailable"
            assert "registered project owner" in unavailable["action"]
            assert not case.goal().get("proven")
    finally:
        offline.rename(selector)
    policy = case.h.config / "fleet.yml"
    expected = policy.read_bytes()
    with patch.object(publication, "_running_plugin", return_value=current):
        policy.write_bytes(expected + b"\n# changed\n")
        pending = case.finish(qa, aud)
        assert pending["status"] == "checking"
        assert not case.goal().get("proven")
        policy.write_bytes(expected)
        with patch.object(case.watch, "registration", return_value=None):
            assert case.finish(qa, aud)["status"] == "held"
            assert not case.goal().get("proven")
        assert case.finish(qa, aud)["status"] == "done"
        assert case.goal()["proven"]
        saved = case.goal()
        case.finish(qa, aud)
        assert case.goal() == saved
    assert case.case.charges() == 3


def test_rejected_observation_cannot_use_the_followup_exception(case):
    setup_release(case)
    rejected = case.checked("QA", "reject")
    assert case.finish(rejected)["reason"] == "check_unproven"
    assert not case.goal().get("outcome_check")
    assert not case.goal().get("proven")
    assert case.case.charges() == 2


def test_merge_result_needs_independent_branch_and_reviewed_tree(case):
    case.begin(result="Merge the reviewed change to staging.", merge=True)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="staging")})
    assert case.plan(order)["status"] == "active"
    case.case.start()
    case.suite.settle(case.case.root, 0)
    revision = case.suite.commit
    h = case.h
    tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    observed = dict(scope=scope, branch="staging", revision=revision, merged=revision, tree=tree)
    qa = checked(case, "QA", "Outcome scope: " + scope + "\nOutcome evidence: " + json.dumps(observed) + "\nPASS")
    assert case.finish(qa)["status"] == "checking"
    h.git_at(h.cwd, "update-ref", "refs/remotes/origin/staging", revision)
    assert case.finish(qa)["status"] == "done"
    assert case.goal()["delivered"]["SYN-2"]["merged"] == revision


def test_registration_rejects_old_version_and_different_destination_without_effects(case):
    from kontor_fleet import direct, outcome

    current, proof = setup_release(case)
    spec = case.goal()["outcomes"]["SYN-2"]
    with patch.object(direct, "_query", return_value=[dict(id="kontor", path=str(current), status="running")]) as query:
        with pytest.raises(ValueError):
            outcome._installed(case.watch, case.h.project, case.h.cwd, dict(spec, destination="other"),
                               proof["revision"], proof)
        query.assert_not_called()
        assert outcome._installed(case.watch, case.h.project, case.h.cwd, spec, proof["revision"], proof) == proof["artifact"]
        query.return_value[0]["status"] = "starting"
        with pytest.raises(ValueError):
            outcome._installed(case.watch, case.h.project, case.h.cwd, spec, proof["revision"], proof)
        query.return_value[0]["status"] = "running"
        for wrong in (dict(running=dict(proof["running"], revision="0" * 40)),
                      dict(tree="9" * 40), dict(revision="f" * 40), dict(artifact="4" * 64),
                      dict(journeys={"open-new-view": dict(passed=False, observed="Failed to open")})):
            with pytest.raises(ValueError):
                outcome._installed(case.watch, case.h.project, case.h.cwd, spec, proof["revision"], dict(proof, **wrong))
        assert all(c.args[0] == ["paseo", "plugin", "ls", "--json"] for c in query.call_args_list)


def test_bounded_shared_target_and_restart_histories():
    """Two reviewed builds share one target. A lost response permits a read only."""
    from itertools import product
    from kontor_fleet import delivery, outcome, reconciliation

    target = "A"
    records = {}
    for key in ("A", "B"):
        spec = dict(INSTALL, scope=key, implicit=False)
        goal = dict(result=REQUEST, outcomes={key: spec})
        record = dict(terms=dict(project="fixture", tasks={key: dict(cwd="/unused")}))
        proposal = dict(scope=key, destination="this Mac", revision=key, running=key, artifact=key,
                        tree=key, journeys={"open-new-view": dict(passed=True, observed="View opened")})
        records[key] = goal, record, "Outcome scope: " + key + "\nOutcome evidence: " + json.dumps(proposal)

    def observed(root, revision, running):
        delivery._require(running == revision == target, "target_changed")
        return target

    def tree(root, command, expression):
        return expression[:1].encode()

    steps = 0
    with patch.object(publication, "installed", observed), patch.object(reconciliation, "_git", tree):
        for start in ("A", "B"):
            for history in product(("A", "B", "restart", "lost", "new-check"), repeat=4):
                target = start
                valid = {"A": True, "B": True}
                stale = {"A": set(), "B": set()}
                attempts = {"A": 0, "B": 0}
                for event in history:
                    if event in ("A", "B"):
                        target = event
                    elif event == "restart":
                        stale = {key: set(json.loads(json.dumps(list(rows)))) for key, rows in stale.items()}
                    elif event == "new-check":
                        attempts[target] += 1
                        valid[target] = True
                    for key, (goal, record, answer) in records.items():
                        valid[key] &= target == key
                        assignment = key + str(attempts[key])
                        qa = dict(assignment=assignment, revision=key, answer=answer, digest=assignment)
                        check = outcome.compare(None, goal, record, {key: dict(QA=qa)}, stale[key])
                        assert bool(check[0]) == valid[key] and bool(check[1]) != valid[key]
                        if event == "lost":
                            assert outcome.compare(None, goal, record, {key: dict(QA=qa)}, stale[key]) == check
                        steps += 1
    assert steps == 10000


def test_registered_runtime_accepts_physical_home_alias_and_refuses_nested_links(tmp_path):
    from pathlib import Path
    from kontor_fleet import direct

    home = tmp_path.resolve() / "home"
    volume = tmp_path.resolve() / "local"
    home.mkdir()
    alias = home / ".local"
    alias.symlink_to(volume, target_is_directory=True)
    plugin = volume / "share/kontor/paseo-plugin/main-releases/r1/apps/paseo-plugin"
    plugin.mkdir(parents=True)
    registered = alias / plugin.relative_to(volume)
    row = dict(id="kontor", status="running", path=str(registered))
    with patch.object(Path, "home", return_value=home), patch.object(direct, "_query", return_value=[row]):
        assert publication._running_plugin() == plugin
        assert publication._physical_plugin(registered) == publication._physical_plugin(plugin)
        shortcut = registered.parent / "shortcut"
        shortcut.symlink_to(plugin, target_is_directory=True)
        for wrong in (shortcut, registered.parent / ".." / "apps/paseo-plugin"):
            row.update(path=str(wrong))
            with pytest.raises(ValueError):
                publication._running_plugin()


def test_pre_release_verification_does_not_require_installation():
    """The permission to release both components does not require that operation."""
    import test_fleet_components as parts
    from kontor_fleet import outcome

    example = parts.Components()
    example.setUp()
    try:
        with patch.object(parts.delivery, "now", parts.WALL_CLOCK):
            c, h = example.c, example.h
            original = c.goal()
            assert original["merge"] and original["release"] == "this Mac"
            assert original["result"].endswith("verify the exact pair before release.")
            module = example.build()
            example.prepare_parallel()
            example.start_component("cli")
            rev = h.git_at(h.cwd, "rev-parse", "HEAD")
            example.render(rev)
            companion = example.settle("companion", example.cli)
            checks = module["checks"] + companion["checks"]
            h.git_at(h.cwd, "update-ref", "refs/remotes/origin/main", rev)
            assert c.finish(*checks[:-1])["status"] != "done"
            assert not c.goal().get("proven")
            assert c.finish(*checks)["status"] == "done"
            goal = c.goal()
            assert goal["proven"] and goal["result"] == original["result"]
            assert goal["merge"] and goal["release"] == "this Mac"
            assert not goal["delivered"]
            assert c.case.charges() == 6
    finally:
        example.doCleanups()
    assert outcome._legacy("Verify the release on this Mac.") == "install"
    assert outcome._legacy("Install and verify both components before release.") == "install"
    assert outcome._legacy("Verify, then release both components.") == "install"
    assert outcome._legacy("Merge and verify the pair before release.") == "merge"


def test_review_alone_cannot_prove_delivery_or_hide_the_original_goal(case):
    from kontor_fleet import outcome

    result = "The new dashboard is released on this Mac."
    case.begin(result=result, merge=True, release="this Mac")
    narrowed = dict(case.order, outcomes={"SYN-2": dict(kind="review")})
    assert case.plan(narrowed).get("reason") == "outcome_narrowed"
    assert not case.records()
    assert case.plan(case.order)["status"] == "active"
    case.case.start()
    case.suite.settle(case.case.root, 0)
    proposal = case.suite.propose("QA")
    assert result in proposal["assignment"]["brief"]
    legacy = dict(result=result, outcomes={"SYN-2": dict(kind="review", implicit=True)})
    _, waiting, _ = outcome.compare(None, legacy, dict(terms=dict(project="p")), {"SYN-2": {}})
    assert "SYN-2" in waiting


def test_release_artifacts_and_actions_are_distinct():
    from kontor_fleet import outcome

    for result in ("Kontor 0.10.0 is released.", "The fix is shipped.", "The fix is rolled out.",
                   "The new view is published and the trace opens.", "The view is running on Igor's Mac."):
        assert outcome._legacy(result) == "install", result
    assert outcome._legacy("The release notes describe the new chip.") == "review"
    assert outcome._legacy("Merge the release workflow fix.") == "merge"
    assert outcome._legacy("Review the release notes, then ship the change.") == "install"
    assert outcome._legacy("Review the changes without deploying them.") == "review"


def test_implicit_source_review_receives_the_actual_request(case):
    original = "The release notes describe the new chip."
    case.begin(result=original)
    assert case.plan(case.order)["status"] == "active"
    case.case.start()
    case.suite.settle(case.case.root, 0)
    brief = case.suite.propose("QA")["assignment"]["brief"]
    assert original in brief and "review alone" in brief


def test_old_review_replays_its_pinned_brief_without_reissuing(case):
    from kontor_fleet import outcome

    case.built()
    with patch.object(outcome, "instruction", return_value=""):
        old = case.suite.propose("QA")
        job, place = case.suite.files(old)
        case.h.deliver(job, place, binding=old["binding"], excluded=("red",))
    assert case.suite.propose("QA")["assignment"] == old["assignment"]
    assert case.case.charges() == 2


def test_ambiguous_legacy_pass_needs_independent_comparison():
    from kontor_fleet import outcome

    record = dict(terms=dict(project="test"))
    old = {"SYN-2": {"QA": dict(answer="PASS", revision="a"*40, assignment="q")}}
    for result in ("Get the new plugin working on my laptop.", "Make the change accessible to everyone."):
        _, waiting, _ = outcome.compare(None, dict(result=result), record, old)
        assert "SYN-2" in waiting, result


def test_only_requested_delivery_constrains_the_plan(case):
    from kontor_fleet import outcome

    case.begin(result="Check the release candidate.")
    plan = {"SYN-2": dict(kind="review")}
    for result in ("Check the release candidate.", "Review the merged result.",
                   "Inspect a deployed version.", "Verify the shipped artifacts.",
                   "Explain how to install the release.", "Test the merge queue.",
                   "Review only. You may deploy.", "Check if the patch is merged."):
        goal = dict(case.goal(), result=result)
        assert outcome.plan(goal, case.terms, plan, {})["SYN-2"]["kind"] == "review", result
        assert outcome._legacy(result) == "review", result
    for result in ("Check the release candidate, then install it.", "Review it and merge it.",
                   "The fix must be deployed.", "Please ship the build.", "It also works on the phone."):
        with pytest.raises(ValueError):
            outcome.plan(dict(case.goal(), result=result), case.terms, plan, {})


@pytest.mark.parametrize("result", [
    "Review the release candidate.", "Review the deployment changes.", "Review the merge result.",
    "Review only. Do not merge or deploy.", "Review the fix. No installation.",
])
def test_review_of_delivery_material_allows_explicit_source_scope(case, result):
    case.begin(result=result)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="review")})
    assert case.plan(order)["status"] == "active"

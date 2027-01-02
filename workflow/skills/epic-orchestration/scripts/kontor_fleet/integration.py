"""Bind component work to managed Git repositories in the existing Goal.

Only an installed project adapter may describe the approved inventory or
attest to a generated tree. No command or import comes from a worktree.
"""

from __future__ import annotations

from importlib import metadata
import json
from pathlib import Path
import re
import subprocess

from . import delivery as d, guidance, lifecycle, reconciliation, verified_qa


def git(root: Path, *args: str) -> str:
    """Read only local objects and references."""
    return reconciliation._git(root, *args).decode().strip()


def project_config(pin: Path) -> Path:
    """Use the original registration even for a retained snapshot."""
    from .project import Project

    project = Project.snapshot_owner(pin) or Project(pin, create_state=False)
    project._profile()
    d._require(project.config == pin or project.retained(pin.name) == pin,
               "goal_changed")
    return project.config


def adapter(config: Path, checkouts: dict, revisions=None) -> dict:
    """Select the trusted integration supplied by the installed project CLI."""
    entries = metadata.entry_points(
        group="kontor_fleet.integration", name="catalog")
    if len(entries) != 1:
        raise d.Hold("component_reader_required",
                     "Install the matching project and workflow readers.")
    return next(iter(entries)).load()(config, checkouts, revisions)


def checkout(root: Path) -> dict:
    """Distinguish linked worktrees, including a replacement at a saved path."""
    d._require(root.is_absolute() and root.resolve(strict=True) == root
               and (root / ".git").is_file(), "checkout_changed")
    paths = git(root, "rev-parse", "--path-format=absolute",
                "--show-toplevel", "--git-common-dir",
                "--absolute-git-dir", "--abbrev-ref", "HEAD").splitlines()
    top, common, admin, branch = paths
    d._require(top == str(root) and branch != "HEAD"
               and Path(admin).parent == Path(common) / "worktrees",
               "checkout_changed")
    # Keep the remote private even if a legacy reader allowed credentials.
    remote = (git(root, "remote", "get-url", "--all", "origin")
              if "origin" in git(root, "remote").splitlines() else None)
    # The volume device number can change on remount. Keep the canonical
    # paths and the persistent identities of both sides of the worktree.
    directory = []
    for path in (root, root / ".git", Path(admin)):
        d._require(not path.is_symlink(), "checkout_changed")
        info = path.stat()
        directory.extend((info.st_ino, getattr(info, "st_birthtime_ns",
                                               getattr(info, "st_birthtime", None))))
    return dict(common=common, branch=branch, git_dir=admin,
                remote=guidance._hash(remote),
                directory=directory)


def slug(origin: str) -> str:
    """Convert a remote to the repository key used by merge callers."""
    name = origin.removesuffix(".git")
    match = re.fullmatch(
        r"(?:git@[^:]+:|(?:https|ssh)://(?:git@)?[^/@]+/)"
        r"([a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+)", name)
    d._require(match, "repository_mismatch")
    return match[1]


def origin(root: Path) -> str:
    """Refuse ambiguous or rewritten remotes."""
    url = git(root, "config", "--local", "--get-all", "remote.origin.url")
    d._require(url and "\n" not in url and
               git(root, "remote", "get-url", "--all", "origin") == url,
               "repository_mismatch")
    slug(url)
    return url


def _check_ref(root: Path, entry: dict) -> None:
    """Require the registered branch and the adapter's tracked mainline."""
    upstream = entry["upstream"]
    d._require(upstream.startswith("refs/remotes/origin/") and
               git(root, "check-ref-format", "--normalize", upstream)
               == upstream, "pinned_refs_mismatch")
    try:
        git(root, "rev-parse", "--verify", upstream + "^{commit}")
    except ValueError as error:
        raise d.Hold("pinned_refs_mismatch",
                     "Refresh the project's tracked integration branch.") from error
    d._require(origin(root) == entry["origin"]
               and checkout(root) == entry["checkout"], "checkout_changed")


def _inventory(config: Path, parts: dict, revisions=None) -> dict:
    """Read repository and output facts without trusting plan-supplied paths."""
    paths = {key: part["cwd"] for key, part in parts.items()}
    try:
        report = adapter(config, paths, revisions)
        d._require(report["repositories"].keys() == parts.keys(),
                   "repository_mismatch")
        return report
    except d.Hold:
        raise
    except (ValueError, OSError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        if revisions:
            raise d.Hold("combination_changed",
                         "Regenerate the pinned outputs and recheck the "
                         "exact component revisions.") from error
        raise d.Hold("task_placement_invalid",
                     "Prepare the registered project worktrees and tracked "
                     "references before planning the components.") from error


def enroll(pin: Path, terms: dict, extension: dict, plans: dict,
           goal: dict) -> None:
    """Append a component plan without replacing any earlier task or hash."""
    from . import lead_goal

    d._require(goal and isinstance(plans, dict) and extension["authorization"] ==
               lead_goal._authorization(goal) and goal["owner"] ==
               terms["owner"] and plans and plans.keys() <= terms["tasks"].keys()
               and "ticket_topic" not in terms, "outside_goal")
    config = project_config(pin)
    existing = dict(extension.get("components", {}))
    for task, requested in plans.items():
        d._require(isinstance(requested, dict) and len(requested) > 1,
                   "goal_invalid")
        for key, item in requested.items():
            d._require(isinstance(key, str)
                       and re.fullmatch("[a-z][a-z0-9-]{0,47}", key)
                       and isinstance(item, dict)
                       and item.keys() == {"cwd", "workspace_id",
                                          "baseline", "result"},
                       "goal_invalid")
            for text in item.values():
                guidance._text(text)
        registered = _inventory(config, requested)["repositories"]
        parts = {}
        for key, item in requested.items():
            root = Path(item["cwd"])
            entry = registered[key]
            d._require(entry.keys() == {"common", "origin", "branch",
                                        "upstream", "dependencies"},
                       "repository_mismatch")
            current = checkout(root)
            d._require(all(current[k] == entry[k] for k in ("branch", "common"))
                       and re.fullmatch("[0-9a-f]{40}", item["baseline"]),
                       "repository_mismatch")
            part = dict(item, **entry, checkout=current)
            _check_ref(root, part)
            git(root, "merge-base", "--is-ancestor", part["baseline"], "HEAD")
            parts[key] = part
        plan = dict(parts=parts, config=str(config), pin=str(pin),
                    owner=terms["owner"], authorization=extension["authorization"],
                    result=guidance._hash(goal["result"]))
        if task in existing:
            # Only an explicit approved planner replay can renew the scope.
            # Preserve repository assignments and the component outcomes.
            before = existing[task]
            d._require(before["parts"] == parts and before["config"] == str(config),
                       "task_fixed")
            if before["authorization"] == plan["authorization"]:
                d._require(before["owner"] == plan["owner"], "missing_authority")
        existing[task] = plan
        for name, part in parts.items():
            if part["cwd"] == terms["tasks"][task]["cwd"]:
                continue
            for other in [*terms["tasks"].values(),
                          *extension.get("initial_qa", {}).values()]:
                d._require(d._checkout_key(other["cwd"]) !=
                           d._checkout_key(part["cwd"]),
                           "checkout_owner_changed")
    extension["components"] = existing
    validate(terms, extension)


def validate(terms: dict, extension: dict) -> None:
    """Validate all reader-side structure before a placement is projected."""
    tasks = terms["tasks"]
    names = {item["workspace_id"] for item in tasks.values()}
    roots = {item["cwd"] for item in tasks.values()}
    for item in extension.get("initial_qa", {}).values():
        names.add(item["workspace_id"])
        roots.add(item["cwd"])
    directories = set()
    for task, plan in extension.get("components", {}).items():
        parts = plan["parts"]
        if "retired" in plan:
            d._require(plan["retired"] in ("completed", "stopped")
                       and plan["authorization"] != extension["authorization"]
                       and guidance._sha(plan["authorization"]), "goal_changed")
        else:
            d._require(plan["owner"] == terms["owner"]
                       and plan["authorization"] == extension["authorization"],
                       "goal_changed")
        d._require(guidance._sha(plan["result"])
                   and len(parts) > 1 and task in tasks, "goal_changed")
        originals = []
        branches, admins = set(), set()
        repositories = {}
        for key, item in parts.items():
            if item["workspace_id"] == tasks[task]["workspace_id"]:
                d._require(all(item[k] == tasks[task][k] for k in
                               ("cwd", "baseline")), "task_fixed")
                originals.append(key)
            else:
                d._require(item["workspace_id"] not in names
                           and item["cwd"] not in roots,
                           "checkout_owner_changed")
                names.add(item["workspace_id"])
                roots.add(item["cwd"])
            directory = tuple(item["checkout"]["directory"])
            # Linked worktrees share the object store. They must still use
            # separate checked-out branches and administrative directories.
            branch = (item["common"], item["branch"])
            admin = item["checkout"]["git_dir"]
            target = (item["origin"], item["upstream"])
            d._require(branch not in branches and admin not in admins
                       and repositories.setdefault(item["common"], target) == target
                       and item["checkout"]["branch"] == item["branch"]
                       and directory not in directories
                       and item["checkout"]["common"] == item["common"]
                       and isinstance(item["dependencies"], list)
                       and set(item["dependencies"]) <= parts.keys(),
                       "repository_mismatch")
            branches.add(branch)
            admins.add(admin)
            directories.add(directory)
        d._require(len(originals) == 1, "task_fixed")
        remaining = set(parts)
        while remaining:
            ready = {k for k in remaining
                     if set(parts[k]["dependencies"]) <= parts.keys() - remaining}
            d._require(ready, "goal_invalid")
            remaining -= ready


def plan(record: dict, task: str) -> dict:
    """Look up only this ticket's authorized components."""
    contract = record.get("lifecycle", {}).get("components", {}).get(task, {})
    d._require(not contract.get("retired"), "goal_changed")
    return contract


def key(record: dict, task: str, component: str | None) -> str | None:
    """Orders predating enrollment always belong to the original component."""
    parts = plan(record, task).get("parts", {})
    if component is None:
        return next((k for k, part in parts.items()
                     if part["cwd"] == record["terms"]["tasks"][task]["cwd"]),
                    None)
    d._require(component in parts, "outside_goal")
    return component


def distinct(task: str, slot: str | None, state: dict) -> bool:
    """Separate writer histories only for two enrolled component slots."""
    token = state.get("delivery") or {}
    if not slot or slot == state.get("slot") or token.get("task") != task:
        return False
    record = d._read(token["id"], expected=token.get("terms_hash"), envelope=True)
    parts = plan(record, task).get("parts", {})
    if not parts:
        return False
    slots = {name: guidance._hash([record["terms"]["project_id"],
                                   item["workspace_id"]])
             for name, item in parts.items()}
    previous = key(record, task, token.get("component"))
    return slots[previous] == state.get("slot") and slot in slots.values()


def source(record: dict, task: str, component: str | None) -> dict:
    """Inherit role, binding and limits from the original assignment."""
    task_terms = record["terms"]["tasks"][task]
    name = key(record, task, component)
    if not name:
        return task_terms
    part = plan(record, task)["parts"][name]
    return dict(task_terms, **{k: part[k] for k in
                              ("cwd", "workspace_id", "baseline")})


def component_of(db, record: dict, task: str, receipt) -> str | None:
    """A writer receipt selects its own component, never one named by a caller."""
    if not plan(record, task):
        return None
    document, _ = guidance._json(Path(receipt), guidance._MAX_EVIDENCE_BYTES)
    token = writer_token(db, document["assignment_id"])
    prior = record["lifecycle"].get("prior_writers", {}).get(task, {})
    d._require(token.get("task") == task or
               prior.get("assignment") == document["assignment_id"],
               "checkpoint_mismatch")
    return token.get("component")


def writer_token(db, assignment: str) -> dict:
    """Read a dispatch through the existing assignment ledger."""
    row = db.execute("""
        SELECT body FROM dispatch JOIN pins ON goal_id=goal
        WHERE assignment_id=?""", (guidance._sha(assignment),)).fetchone()
    d._require(row, "writer_unsettled")
    state = json.loads(row[0])
    d._require(state["attempts"][-1]["assignment_id"] == assignment,
               "checkpoint_mismatch")
    return state.get("delivery", {})


def current(record: dict, task: str, component: str | None) -> dict:
    """Recheck catalog ownership and materialized worktree identity."""
    contract = plan(record, task)
    if not contract:
        return {}
    part = contract["parts"][key(record, task, component)]
    _check_ref(Path(part["cwd"]), part)
    return part


def inputs(db, identity: str, record: dict, task: str, part: dict) -> dict:
    """Bind each input revision to its own latest settled builder."""
    from . import successor

    dependencies = {}
    pending = list(part.get("dependencies", []))
    while pending:
        dep = pending.pop()
        if dep in dependencies:
            continue
        entry = current(record, task, dep)
        root = Path(entry["cwd"])
        head = git(root, "rev-parse", "HEAD")
        verified_qa.checkout(root, head)
        writer, evidence, *_ = lifecycle._writer(
            db, identity, task, component=(
                None if dep == key(record, task, None) else dep))
        successor.validate_input(db, identity, record, task, dep, writer, evidence, head)
        d._require(not successor.disputed_input(db, writer), "writer_unsettled")
        successor.ancestors(db, writer_token(db, writer))
        dependencies[dep] = dict(writer=writer, evidence=evidence,
                                 revision=head)
        pending.extend(entry["dependencies"])
    return dependencies


def combination(db, identity: str, record: dict, task: str, component,
                revision: str, *, prepared=None, historical_inputs=None) -> tuple[dict, dict]:
    """Seal the exact reviewed input set, including generated output hashes."""
    contract = plan(record, task)
    parts = contract["parts"]
    name = key(record, task, component)
    part = current(record, task, component)
    if historical_inputs is None:
        dependencies = inputs(db, identity, record, task, part)
    else:
        # Only for a sealed historical segment or an optimistic render.
        # Settlement always re-reads the current writers in its transaction.
        d._require(prepared is None, "combination_changed")
        dependencies = historical_inputs
        expected = set()
        pending = list(part["dependencies"])
        while pending:
            dep = pending.pop()
            if dep not in expected:
                expected.add(dep)
                pending.extend(current(record, task, dep)["dependencies"])
        d._require(expected == dependencies.keys() and all(
            re.fullmatch("[0-9a-f]{40}", proof["revision"])
            for proof in dependencies.values()), "combination_changed")
    revisions = {dep: item["revision"] for dep, item in dependencies.items()}
    revisions[name] = revision
    config = project_config(Path(contract["pin"]))
    d._require(str(config) == contract["config"], "goal_changed")
    # Recheck the registered inventory inside the transaction. Reuse
    # rendering only for the very same immutable Git pair, re-bound below.
    report = _inventory(config, parts, revisions if prepared is None else None)
    for k, observed in report["repositories"].items():
        d._require(all(observed[field] == parts[k][field] for field in
                       ("origin", "branch", "common", "upstream",
                        "dependencies")), "repository_mismatch")
    seal = dict(component=name, repository=part["origin"], revision=revision,
                result=contract["result"], inputs=dependencies)
    if prepared is not None:
        d._require(dict(seal, generated=prepared["generated"]) == prepared
                   and guidance._sha(prepared["generated"]), "combination_changed")
        return prepared, {}
    outputs = report["outputs"].get(name, {})
    # An independent writer needs project validation, never authority
    # to replace generated files without their checked inputs.
    d._require(bool(dependencies) == bool(outputs), "combination_changed")
    return dict(seal, generated=guidance._hash(outputs)), outputs


def prepare_result(project, assignment, payload):
    """Render outside the reservation lock. Exact settled replays need no files."""
    with d._reader(project, False) as db:
        if db is None or not db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'").fetchone():
            return None
        row = db.execute("""
            SELECT body FROM dispatch JOIN pins ON goal_id=goal
            LEFT JOIN results USING (assignment_id)
            WHERE pins.assignment_id=? AND results.assignment_id IS NULL""",
                         (assignment,)).fetchone()
        if not row:
            return None
        token = json.loads(row[0]).get("delivery") or {}
        if not token.get("lifecycle") or token.get("review"):
            return None
        identity, task = token["id"], token["task"]
        record = d._read(identity, expected=token["terms_hash"], envelope=True)
        component = token.get("component")
        contract = plan(record, task)
        if not contract:
            return None
        revision = payload.get("revision")
        d._require(isinstance(revision, str) and re.fullmatch("[0-9a-f]{40}", revision),
                   "checkpoint_mismatch")
        part = current(record, task, component)
        observed = inputs(db, identity, record, task, part)
    # Even a read transaction blocks concurrent commits in rollback mode.
    return combination(None, identity, record, task, component, revision,
                       historical_inputs=observed)


def prepare_publication(identity, record, only=None):
    """Render fresh immutable pairs without holding the proof reader open."""
    from . import lead_goal

    prepared = {}
    for task, contract in (record or {}).get("lifecycle", {}).get("components", {}).items():
        if contract.get("retired") or (only and task != only):
            continue
        for name, part in contract["parts"].items():
            # Even a peer without inputs may be forbidden to change a pin.
            # Recheck old results as well as newly settled revisions.
            with d._reader(record["terms"]["project"], False) as db:
                # An enrolled consumer may not have started yet. Its base
                # need not contain a pin or any generated output at all.
                if not {"dispatch", "pins", "results"} <= lead_goal._tables(db):
                    continue
                slot = None if name == key(record, task, None) else name
                try:
                    lifecycle._writer(db, identity, task, component=slot)
                except d.Hold:
                    # _prove checks every writer again under the proof
                    # lock. A missing render cannot qualify for release.
                    continue
                observed = inputs(db, identity, record, task, part)
            revision = git(Path(part["cwd"]), "rev-parse", "HEAD")
            prepared[task, name], _ = combination(
                None, identity, record, task, name, revision, historical_inputs=observed)
    return prepared


def published_inputs(parts: dict, inputs: dict) -> None:
    """Only exact, integrated input revisions qualify for publication."""
    for name, proof in inputs.items():
        part = parts[name]
        root = Path(part["cwd"])
        try:
            git(root, "merge-base", "--is-ancestor", proof["revision"], part["upstream"])
        except ValueError as error:
            raise d.Hold("dependency_unpublished",
                         "Integrate the checked dependency and refresh the tracked "
                         "mainline before publishing its consumer.") from error


def companion_outcomes(record, companions, delivered, waiting, repeat):
    """A delivered ticket also needs each reviewed companion on its own registered mainline."""
    from . import outcome, quality

    for (task, name), reviews in companions.items():
        result = delivered.get(task)
        if not result or result["kind"] == "review":
            continue
        part = current(record, task, name)
        branch = part["upstream"].removeprefix("refs/remotes/origin/")
        root = Path(part["cwd"])
        qa, audit = reviews["QA"], reviews["AUD"]
        revision = qa["revision"]
        scope = [line for line in qa["answer"].splitlines() if line.startswith("Outcome scope: ")]
        if scope != ["Outcome scope: " + result["scope"]]:
            waiting[task] = f"Have independent QA compare {name} with the original outcome."
            repeat[task] = qa["assignment"]
            del delivered[task]
            continue
        try:
            tree = git(root, "rev-parse", revision + "^{tree}")
            # Only an independently witnessed squash can substitute for the exact SHA.
            data = quality._line(audit["answer"], "Outcome evidence: ")
            merged = revision
            if "merged" in data:
                d._require(data.get("scope") == result["scope"] and data.get("branch") == branch
                           and data.get("revision") == revision and data.get("tree") == tree)
                merged = data["merged"]
            merged_tree = data.get("merged_tree", tree)
            if "merged_tree" in data:
                d._require(merged != revision)
            outcome._merged(root, part["baseline"], revision, merged_tree, merged, branch,
                            squash="merged_tree" in data)
        except (OSError, ValueError, RuntimeError):
            waiting[task] = f"Check the reviewed {name} revision against its registered origin/{branch}."
            repeat[task] = audit["assignment"]
            del delivered[task]
            continue
        facts = dict(
            repository=slug(part["origin"]), revision=revision, tree=tree, merged=merged,
            branch=branch, review=qa["assignment"], observation=audit["assignment"], evidence=audit["digest"])
        if "merged_tree" in data:
            facts["merged_tree"] = merged_tree
        result.setdefault("components", {})[name] = facts


def publication_target(record: dict, task: str, repository: str | None,
                       source_root, destination) -> str | None:
    """Match actual merge repository or install checkout to its approval."""
    contract = plan(record, task)
    primary = key(record, task, None)
    name = None
    if contract:
        if destination and source_root and not repository:
            repository = slug(origin(Path(source_root)))
        d._require(repository and source_root, "repository_required")
        names = [k for k, part in contract["parts"].items()
                 if slug(part["origin"]) == repository]
        if len(names) > 1:
            # A shared repository name cannot select the publication branch.
            # Require the registered source and its original worktree identity.
            actual = Path(source_root)
            names = [k for k in names if Path(contract["parts"][k]["cwd"]) == actual]
            d._require(len(names) == 1, "repository_mismatch")
            current(record, task, names[0])
        d._require(len(names) == 1, "repository_mismatch")
        name = names[0] if names[0] != primary else None
    if source_root or repository:
        d._require(source_root, "repository_required")
        root = Path(source_root).resolve(strict=True)
        authorized = lifecycle._workspace(record, task, name)
        d._require(git(root, "rev-parse", "--show-toplevel") == str(root)
                   and lifecycle._repository(root) ==
                   lifecycle._repository(authorized)
                   and (not destination or root == authorized),
                   "repository_mismatch")
        if repository:
            d._require(slug(origin(root)) == repository,
                       "repository_mismatch")
    return name


def verify(db, record: dict, goal: dict, identity: str, task: str,
           component, writer: str, reviews: dict, given: dict, *, prepared, publishing=False) -> None:
    """Prove both the individual decisions and the exact dependent pair."""
    from . import successor

    token = writer_token(db, writer)
    contract = plan(record, task)
    root = lifecycle._workspace(record, task, component)
    if "checkout" in token and root.exists():
        d._require(checkout(root) == token["checkout"], "checkout_changed")
    if not contract and "follows" not in token:
        return
    if contract:
        if not token:
            prior = record["lifecycle"]["prior_writers"][task]
            d._require(prior["assignment"] == writer and not component,
                       "checkpoint_mismatch")
            token = dict(id=identity, task=task)
        d._require(contract["result"] == guidance._hash(goal["result"]),
                   "goal_changed")
        current(record, task, component)
    successor.ancestors(db, token)
    revision = git(root, "rev-parse", "HEAD")
    verified_qa.checkout(root, revision)
    d._require(reviews.keys() == {"QA", "AUD"}, "check_unproven")
    qa = reviews["QA"][1]["delivery"]["review"]
    successor.checks(db, token, writer, qa["builder"], goal["owner"],
                     revision, given)
    if contract:
        name = key(record, task, component)
        candidate = (prepared or {}).get((task, name))
        d._require(candidate, "combination_changed")
        seal, _ = combination(db, identity, record, task,
                              component, revision, prepared=candidate)
        if contract["parts"][name]["dependencies"]:
            for _, state in reviews.values():
                d._require(state["delivery"]["review"].get("combination")
                           == seal, "combination_changed")
            if publishing:
                published_inputs(contract["parts"], seal["inputs"])

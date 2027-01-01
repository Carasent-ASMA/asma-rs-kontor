"""Save and extend the delivery record of an approved goal. Leads can only inspect it."""

from __future__ import annotations

import json
import os
import stat
import tempfile
from pathlib import Path

from . import delivery as d, guidance, lifecycle, plan_history, supervision, watcher


def _bindings(pin, terms, supervisor):
    """Use the approved writer's own team. Never choose between ambiguous seats."""
    settings = watcher._settings(pin)
    roles = settings["roles"]
    groups = set()
    for task in terms["tasks"].values():
        key = task["binding"]
        parts = key.split("/")
        d._require(len(parts) == 3 and parts[0] == "team" and parts[1])
        d._require(roles.get(key) == task["role"])
        groups.add(key.rsplit("/", 1)[0])
    d._require(len(groups) == 1, "ambiguous_team")
    prefix = groups.pop() + "/"
    reviewers = {}
    for role in lifecycle.OPERATIONS:
        matches = [
            b
            for b in settings["watch_bindings"]
            if b.startswith(prefix)
            and roles.get(b) == role
            and (role != "AUD" or b.rsplit("/", 1)[-1] in {"audit", "inspector"})
        ]
        d._require(len(matches) == 1, "ambiguous_team")
        reviewers[role] = matches[0]
    _registered(pin, terms, supervisor, reviewers)
    return reviewers


def _registered(pin, terms, supervisor, reviewers):
    d._require(
        pin == supervisor._selected() and guidance._config(pin)[0] == terms["project"]
    )
    grant = guidance._sha(terms["grant"])
    bindings = {t["binding"]: t["role"] for t in terms["tasks"].values()}
    bindings.update({binding: role for role, binding in reviewers.items()})
    for binding, role in bindings.items():
        d._require(watcher._eligible(pin, binding)[0] == role)
        d._require(supervisor.registration(pin, binding) == grant, "missing_authority")
    d._require(pin == supervisor._selected(), "goal_changed")


def _new_record(identity, record):
    """Create without clobbering a concurrent decision, including a stop."""
    folder = d._folder()
    folder.mkdir(mode=0o700, exist_ok=True)
    info = folder.lstat()
    d._require(
        stat.S_ISDIR(info.st_mode)
        and info.st_uid == os.getuid()
        and not info.st_mode & 0o077
    )
    raw = json.dumps(record, sort_keys=True, allow_nan=False).encode()
    d._require(len(raw) <= 128 * 1024)
    with tempfile.NamedTemporaryFile(dir=folder) as stream:
        stream.write(raw)
        stream.flush()
        os.fsync(stream.fileno())
        os.link(stream.name, folder / (identity + ".json"))
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _admit(db, terms, extension, dispositions, *, unchanged=(), legacy=None):
    d.check_challenge(db, terms, extension, unchanged=unchanged)
    d._require(plan_history.legacy_activity(db, terms) == (legacy or {}), "existing_order")
    return plan_history.publication(db, terms, extension, dispositions)


def publish(
    supervisor,
    terms,
    *,
    authorization,
    routes=None,
    excluded_vendors=(),
    initial_qa=None,
    takeover=False,
    quality=None,
    prior_writers=None,
    approved_goal=None,
    dispositions=None,
    components=None,
):
    """Kontor only, for a goal the operator started. A Paseo session cannot call it.

    The digest names that approval. With `takeover`, tasks of the epic that already have
    orders retain their original results, limits and stops. An explicit initial check
    may refer to a prior writer without taking over its order.
    """
    d._require(not os.environ.get("PASEO_AGENT_ID"), "operator_required")
    authorization = guidance._sha(authorization)
    terms = json.loads(json.dumps(terms, allow_nan=False))
    d._require(terms.get("schema") == "kontor/goal@1")
    d._validate_goal(terms)
    d._validate_limits(terms, delegated=True)
    d._require(all("review_sha256" not in t for t in terms["tasks"].values()))
    d._time(terms["deadline"] or d._NO_DEADLINE)
    project, epic = terms["project"], terms["epic"]
    identity = d.goal_id(project, epic)
    pin = supervisor._selected()
    bindings = _bindings(pin, terms, supervisor)
    routes = {} if routes is None else routes
    d._require(isinstance(routes, dict) and routes.keys() <= bindings.keys())
    extension = dict(
        schema="kontor/lifecycle@1",
        terms_hash=guidance._hash(terms),
        authorization=authorization,
        parent_proof=supervision.parent_identity(terms["owner"]),
        reviewers={
            role: dict(binding=key, routes=routes.get(role, []))
            for role, key in bindings.items()
        },
    )
    if quality:
        d._require(all(not item or "challenge" in item for item in quality.values()), "goal_changed")
        extension["quality"] = quality
    if initial_qa is not None:
        extension["initial_qa"] = initial_qa
    if excluded_vendors:
        extension["excluded_vendors"] = list(excluded_vendors)
    if components is not None:
        from . import integration
        integration.enroll(pin, terms, extension, components, approved_goal)
    lifecycle.validate(terms, extension)
    legacy = plan_history.recheck_legacy(terms, extension)
    record = dict(status="active", terms=terms, lifecycle=extension)
    with supervision.owner(project, "publish-" + identity) as held:
        d._require(held, "publisher_busy")
        if (d._folder() / (identity + ".json")).exists():
            d._require(d._read(identity, envelope=True) == record, "goal_changed")
            if "ticket_topic" in terms:
                with guidance._history(project, wait=False) as db:
                    _admit(db, terms, extension, dispositions, legacy=legacy)
            return identity
        # Serialize first publication with first placement. Existing work needs
        # its original evidence and migration path, never a new budget.
        _registered(pin, terms, supervisor, bindings)
        d._require(
            supervision.parent_identity(terms["owner"]) == extension["parent_proof"]
        )
        with guidance._history(project, wait=False) as db:
            # A private narrow migration can precede first dispatch. Do not
            # shadow one merely because it covers a different task in this epic.
            audited = set()
            for key, other, tasks in _others(project, identity):
                if takeover and other.get("role") == "AUD" and other["epic"] == epic:
                    _overlap(db, key, other, tasks & terms["tasks"].keys(), terms, prior_writers or {},
                              approved_goal, authorization)
                    audited |= tasks  # A one-time audit reads older work. It is no plan for this epic.
                    continue
                d._require(
                    other["epic"] != epic and terms["tasks"].keys().isdisjoint(tasks),
                    "overlapping_goals",
                )
            for name in terms["tasks"]:
                d._require(
                    not d._enrolled(db, project, epic, name)[0], "overlapping_goals"
                )
            accounted = _admit(db, terms, extension, dispositions, legacy=legacy)
            before = _ordered(db, epic, terms["tasks"], quality, accounted=accounted) | audited
            prior = prior_writers or {}
            d._require((takeover or not before) and before & terms["tasks"].keys() == prior.keys(), "existing_order")
            if prior:
                from . import prior_writer
                extension["prior_writers"] = prior
                for name in prior:
                    prior_writer.recheck(db, terms, extension, name)
            if before:
                extension["before"] = sorted(before)
                lifecycle.validate(terms, extension)
            d._budget(db, identity, terms, debit=1)
            d._time(terms["deadline"] or d._NO_DEADLINE)
            _new_record(identity, record)
        d._require(d._read(identity, envelope=True) == record, "goal_changed")
    return identity


def _others(project, identity):
    """The terms of every other record of the project, with the tickets it names."""
    for file in d._folder().glob("?" * 64 + ".json"):
        if file.stem != identity:
            prior = guidance._json(file, private=True)[0]
            terms = prior["terms"]
            if terms["project"] == project:
                yield file.stem, terms, {*(terms["tasks"] if "tasks" in terms else [terms["task"]]),
                              *prior.get("lifecycle", {}).get("planned", {})}


def _overlap(db, key, other, shared, terms, prior, goal, authorization):
    from . import prior_writer

    for task in shared:
        d._require(other.get("role") == "AUD", "overlapping_goals")
        d._require(task in prior, "existing_order")
        prior_writer.interrupted_audit(db, key, terms, task, prior[task], goal, authorization)


def _ordered(db, epic, tasks, quality, *, accounted=()):
    """Only an enrolled challenge can account for earlier settled advice on that task."""
    if not db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch'").fetchone():
        return set()
    challenges = {key: policy["challenge"] for key, policy in (quality or {}).items() if "challenge" in policy}
    before = set()
    from . import dispatch

    for name, consultation, order, raw, index, settled in db.execute(
        """WITH selected AS (
             SELECT q.key AS task, d.rowid AS latest, d.body AS chosen
             FROM json_each(?) q JOIN pins p ON p.assignment_id=q.value JOIN dispatch d ON d.goal=p.goal_id
           )
           SELECT json_extract(a.value,'$.work_key[1]'), json_type(d.body,'$.plan_challenge'),
                  d.goal, d.body, a.key, EXISTS (
               SELECT 1 FROM selected s JOIN results r
                 ON r.assignment_id=json_extract(d.body,'$.attempts[#-1].assignment_id')
               WHERE s.task=json_extract(a.value,'$.work_key[1]') AND json_extract(a.value,'$.work_key[0]')='LSA'
                 AND r.outcome='received' AND d.rowid<=s.latest
                 AND (d.rowid=s.latest OR json_extract(d.body,'$.plan_challenge.epic') IS NOT NULL)
                 AND json_extract(d.body,'$.plan_challenge.project_id')=json_extract(s.chosen,'$.plan_challenge.project_id')
                 AND json_extract(d.body,'$.plan_challenge.task')=s.task
                 AND json_extract(d.body,'$.plan_challenge.epic') IS json_extract(s.chosen,'$.plan_challenge.epic')
             )
           FROM dispatch d, json_each(d.body,'$.attempts') a
           WHERE json_extract(a.value,'$.writer_epic')=?
              OR json_extract(a.value,'$.work_key[1]') IN (SELECT key FROM json_each(?))
        """, (json.dumps(challenges), epic, json.dumps(tasks))):
        # _admit has matched this exact set against pins and results in this transaction.
        if accounted and consultation and name in challenges and name in tasks:
            if json.loads(raw)["attempts"][-1]["assignment_id"] in accounted:
                continue
        if settled:
            attempts = json.loads(raw)["attempts"]
            if index != len(attempts) - 1:
                attempt = attempts[index]
                pin = db.execute("SELECT prompt_hash FROM pins WHERE goal_id=? AND assignment_id=?",
                                 (order, attempt["assignment_id"])).fetchone()
                d._require(pin and pin[0] and dispatch._unused_readiness(attempt, pin[0]), "existing_order")
            continue
        if consultation and name in tasks and name in challenges:
            from . import architect
            if architect.inactive_advice(db, order, json.loads(raw), name, challenges[name]):
                continue
        # A prior builder for this same key can never account for a missing or newer challenge.
        d._require(not consultation or name not in tasks, "existing_order")
        if name:
            before.add(name)
    return before


def extend(supervisor, identity, terms, *, authorization, routes=None, excluded_vendors=(), initial_qa=None,
           quality=None, prior_writers=None, approved_goal=None, dispositions=None, components=None):
    """Kontor only. Add tasks, or renew the lead's session, inside a goal the operator started.

    An existing task never changes. Runs, results and stops stay with this record, and every
    earlier order stays bound to the version it was reserved under.
    """
    d._require(not os.environ.get("PASEO_AGENT_ID"), "operator_required")
    record = d._read(identity, envelope=True, publisher_status=d._raw(identity)["status"])
    d._require(record["status"] not in ("revoked", "cancelled"), record["status"])
    old, pinned = record["terms"], record["lifecycle"]
    d._require(old.get("ticket_topic") == terms.get("ticket_topic"), "goal_changed")
    tasks = json.loads(json.dumps({**terms["tasks"], **old["tasks"]}))
    d._require(all(tasks[name] == task for name, task in terms["tasks"].items()), "task_fixed")
    new_prior = prior_writers or {}
    prior = {**pinned.get("prior_writers", {}), **new_prior}
    d._require(tasks.keys() & set(pinned.get("before", [])) == prior.keys()
               and new_prior.keys().isdisjoint(old["tasks"]), "existing_order")
    if prior:
        d._require(terms["owner"] == old["owner"] and terms["grant"] == old["grant"], "missing_authority")
    d._require(all(old[key] == terms[key] for key in ("schema", "project", "project_id", "epic", "limits",
                                                      "deadline", "lease_seconds", "replacement")), "goal_changed")
    if record["status"] != "active" or old["owner"] != terms["owner"]:
        # Only a new approved goal reaches this. The earlier one is finished, stopped or paused.
        d._require(pinned["authorization"] != authorization, record["status"])
    grown = dict(old, tasks=tasks, owner=terms["owner"], grant=terms["grant"])
    pin = supervisor._selected()
    bindings = _bindings(pin, grown, supervisor)
    d._require(bindings == {role: spec["binding"] for role, spec in pinned["reviewers"].items()}, "ambiguous_team")
    routes = {role: spec["routes"] for role, spec in pinned["reviewers"].items()} | (routes or {})
    extension = dict(pinned, terms_hash=guidance._hash(grown), authorization=guidance._sha(authorization),
                     parent_proof=supervision.parent_identity(grown["owner"]),
                     reviewers={role: dict(binding=key, routes=routes[role]) for role, key in bindings.items()})
    previous = pinned.get("quality", {})
    renewed = set()
    if quality:
        d._require(previous.keys() <= quality.keys() and all(
            not item or name in previous or "challenge" in item for name, item in quality.items()), "goal_changed")
        renewed = {key for key in previous if previous[key] != quality[key]}
        d._require(not renewed or (approved_goal and "ticket_topic" not in old
                   and renewed <= terms["tasks"].keys() and renewed.isdisjoint(prior)), "goal_changed")
        extension["quality"] = quality
    if prior:
        extension["prior_writers"] = prior
        d._require(extension["parent_proof"] == pinned["parent_proof"], "missing_authority")
    checks = {**(initial_qa or {}), **pinned.get("initial_qa", {})}
    d._require(all(checks[name] == value for name, value in (initial_qa or {}).items()), "task_fixed")
    if checks:
        extension["initial_qa"] = checks
    # Preserve the original standalone list and its hash on an unchanged replay.
    previous_vendors = set(pinned.get("excluded_vendors", []))
    vendors = previous_vendors.union(excluded_vendors)
    if vendors and ("ticket_topic" not in grown or vendors != previous_vendors):
        extension["excluded_vendors"] = sorted(vendors)
    # A new authorization for unrelated work must not reopen old
    # components. Retain the terminal reason, including unproven stops.
    # Reusing a ticket requires explicit enrollment of its exact parts.
    if record["status"] in ("completed", "stopped") and pinned.get("components"):
        extension["components"] = {
            name: dict(plan, retired=plan.get("retired", record["status"]))
            for name, plan in pinned["components"].items()}
    for name, plan in extension.get("components", {}).items():
        d._require(not plan.get("retired") or name not in terms["tasks"]
                   or name in (components or {}), "goal_changed")
    if components is not None:
        from . import integration
        integration.enroll(pin, grown, extension, components, approved_goal)
    lifecycle.validate(grown, extension)
    legacy = plan_history.recheck_legacy(grown, extension, previous=record)
    if (grown, extension, "active") == (old, pinned, record["status"]):
        if "ticket_topic" in grown:
            with guidance._history(grown["project"], wait=False) as db:
                d._require(d._read(identity, envelope=True) == record, "goal_changed")
                _admit(db, grown, extension, dispositions, legacy=legacy)
        return identity
    versions = [*record.get("versions", []), [guidance._hash(old), guidance._hash(pinned)]]
    updated = dict(record, status="active", terms=grown, lifecycle=extension, versions=versions)
    with supervision.owner(grown["project"], "publish-" + identity) as held:
        d._require(held, "publisher_busy")
        with guidance._history(grown["project"], wait=False) as db:
            added = tasks.keys() - old["tasks"].keys()
            linked = extension.get("components", {}).keys() - pinned.get("components", {}).keys()
            if renewed:
                from . import architect
                for key in renewed:
                    architect.renewal(db, old, key, previous[key], quality[key], approved_goal, authorization)
            unchanged = (old["tasks"].keys() - renewed if (added or linked) and record["status"] == "active"
                         and "ticket_topic" not in old and pinned["authorization"] == authorization else ())
            _admit(db, grown, extension, dispositions, unchanged=unchanged, legacy=legacy)
            earlier = _ordered(db, None, dict.fromkeys(added | renewed), quality)
            d._require(earlier - renewed == new_prior.keys(), "existing_order")
            for key, other, names in _others(grown["project"], identity) if added or linked else ():
                _overlap(db, key, other, (added | linked) & names, grown, new_prior, approved_goal, authorization)
            for name in added:
                if name in new_prior:
                    from . import prior_writer
                    prior_writer.recheck(db, grown, extension, name)
                    continue
                d._require(d._enrolled(db, grown["project"], grown["epic"], name, renewing=identity)[0] == identity, "overlapping_goals")
            lifecycle._replace(identity, record, updated)
    return identity


def inspect(pin, epic, task, supervisor):
    """Owner-only discovery. An available role is never permission to skip dispatch."""
    project = guidance._config(pin)[0]
    owner = guidance._text(os.environ.get("PASEO_AGENT_ID"))
    with d._snapshot(project) as db:
        identity, expected = d._enrolled(db, project, epic, task)
        d._require(identity, "missing_authority")
        record = d._read(identity, expected=expected, envelope=True)
    terms = record["terms"]
    d._require(
        terms["owner"] == owner
        and terms["epic"] == epic
        and terms["project"] == project
    )
    extension = record.get("lifecycle", {})
    writer = terms["tasks"].get(task)
    if not writer and task in extension.get("planned", {}):
        (writer,) = terms["tasks"].values()
    d._require(writer)
    roles = {
        role: spec["binding"] for role, spec in extension.get("reviewers", {}).items()
    }
    proof = supervision.parent_identity(owner)
    _registered(pin, terms, supervisor, roles)
    d._require(extension.get("parent_proof", proof) == proof)
    with d._snapshot(project) as db:
        d._require(
            (identity, expected) == d._enrolled(db, project, epic, task), "goal_changed"
        )
        d._require(d._read(identity, envelope=True) == record, "goal_changed")
        d._time(terms["deadline"] or d._NO_DEADLINE)
        remaining = d._budget(db, identity, terms)
        d._budget(db, identity, terms, debit=1)
    return dict(
        status="proposal",
        proposal_only=True,
        native_actuation_authorized=False,
        delivery_id=identity,
        **({"ticket_topic": terms["ticket_topic"]} if "ticket_topic" in terms else {"epic": epic}),
        task=task,
        bindings=roles if task in extension.get("prior_writers", {}) else {writer["role"]: writer["binding"], **roles},
        **(dict(components={
            key: {field: part[field] for field in ("cwd", "workspace_id", "result")}
            for key, part in extension["components"][task]["parts"].items()
        })
           if task in extension.get("components", {}) else {}),
        initial_qa=extension.get("initial_qa", {}).get(task),
        replacement=terms["replacement"],
        deadline=terms["deadline"],
        remaining=remaining,
    )


def validate_checkouts(terms, checks):
    d._require(
        isinstance(checks, dict) and checks and checks.keys() <= terms["tasks"].keys()
    )
    used = {t["workspace_id"] for t in terms["tasks"].values()}
    paths = {t["cwd"] for t in terms["tasks"].values()}
    for check in checks.values():
        d._require(isinstance(check, dict) and check.keys() == {"cwd", "workspace_id"})
        path = Path(guidance._text(check["cwd"]))
        space = guidance._text(check["workspace_id"])
        d._require(
            path.is_absolute()
            and ".." not in path.parts
            and str(path) not in paths
            and space not in used
        )
        used.add(space)
        paths.add(str(path))


def pending(db, identity, task, assignment, revision):
    """A separate, explicitly pinned QA checkout may inspect an unsettled writer."""
    from . import dispatch, reply, verified_qa

    record = d._read(identity, envelope=True)
    ext = record["lifecycle"]
    target = ext.get("initial_qa", {}).get(task)
    d._require(target and db is not None, "review_not_delegated")
    row = db.execute(
        """SELECT goal,body FROM dispatch JOIN pins ON goal=goal_id
                        WHERE assignment_id=?""",
        (guidance._sha(assignment),),
    ).fetchone()
    d._require(row, "missing_history")
    goal, body = row
    state = json.loads(body)
    token = state.get("delivery") or {}
    attempt = state["attempts"][-1]
    pin = ext.get("prior_writers", {}).get(task)
    if pin and assignment == pin["assignment"]:
        from . import prior_writer
        d._require(assignment == pin["assignment"] and revision == pin["revision"]
                   and prior_writer.recheck(db, record["terms"], ext, task) == state, "checkpoint_mismatch")
        ceiling = pin["ceiling"]
    else:
        if pin:
            from . import prior_writer, successor
            if link := token.get("follows"):
                d._require(link["prior"] == pin["assignment"], "checkpoint_mismatch")
                prior_writer.original(db, pin)
                successor.ancestors(db, token)
            else:
                d._require(prior_writer.follows(db, pin, state.get("correction_proof")),
                           "checkpoint_mismatch")
            d._require(d._utc(token["ceiling"]) <= d._utc(pin["ceiling"]), "checkpoint_mismatch")
        d._require(
            token.get("id") == identity
            and token.get("task") == task
            and [token.get("terms_hash"), token.get("lifecycle")]
            in [[ext["terms_hash"], guidance._hash(ext)], *record.get("versions", [])]
            and not token.get("review")
            and state.get("phase") == "accepted"
            and attempt["assignment_id"] == assignment
            and attempt.get("accepted_id")
            and attempt.get("work_key") == [record["terms"]["tasks"][task]["role"], task]
            and attempt["agent_id"] != record["terms"]["owner"],
            "writer_unsettled",
        )
        dispatch._check_reservation(db, goal, state["slot"], state)
        d.check_notice(
            record["terms"]["project"],
            goal,
            state,
            reply._registered(db, goal, state["watch_intent"]),
        )
        ceiling = token["ceiling"]
    d.check(state)
    root = lifecycle._workspace(record, task)
    frozen = Path(target["cwd"])
    d._require(
        frozen.resolve(strict=True) == frozen
        and root.resolve(strict=True) == root
        and root != frozen
        and (frozen / ".git").is_file()
        and lifecycle._repository(frozen) == lifecycle._repository(root),
        "checkout_changed",
    )
    lifecycle._writer_checkout(root, revision, state)
    verified_qa.checkout(frozen, revision)
    slot = guidance._hash([record["terms"]["project_id"], target["workspace_id"]])
    d._require(slot != state["slot"])
    review = dict(
        role="QA",
        revision=revision,
        writer=assignment,
        builder=attempt["agent_id"],
        slot=slot,
        ceiling=ceiling,
        initial=True,
        writer_state=guidance._hash(state),
    )
    for previous, version in db.execute(
        """
        SELECT json_extract(body,'$.delivery.review.revision'),
               json_extract(body,'$.delivery.review.writer_state') FROM dispatch
         WHERE json_extract(body,'$.delivery.review.writer')=?
           AND json_extract(body,'$.delivery.review.initial')=1""",
        (assignment,),
    ):
        d._require(
            previous == revision and version == review["writer_state"],
            "checkpoint_mismatch",
        )
    d.check(state)
    if findings := token.get("follows", {}).get("reassessments"):
        review["reassessments"] = findings
    return lifecycle._next(db, identity, review)


def _hinted(attempt, owner, accepted, latest):
    """Whether the lead's own hints are the only inputs after the accepted one."""
    from . import dispatch

    title, later = None, None
    for row in dispatch._worker_timeline(attempt["agent_id"])["items"]:
        if row.get("type") == "user_message":
            message = (None, row.get("text"), row.get("messageId"))
        elif str(row.get("callId", "")).startswith("paseo-agent-message:"):
            # Notices and messages of earlier work are no part of this order.
            if later is None and row["callId"].split(":")[1] not in (attempt["accepted_id"], accepted):
                continue
            message = dispatch._structured_parent_text(row)
            d._require(message, "writer_unsettled")
        else:
            continue
        if message[2] == attempt["accepted_id"]:
            title = message[1].splitlines()[0]
        if later is None:
            later = [] if message[2] == accepted else None
        elif message[0] != attempt["agent_id"]:  # Its own outgoing message is no input.
            later.append(message)
    return (
        bool(later)
        and later[-1][2] == latest
        and all(
            sender == owner and dispatch._hint_text(text, title)
            for sender, text, _ in later
        )
    )


def idle(state, terms):
    """Require the last accepted input to be complete under the pinned session."""
    from . import continuation, dispatch

    attempt = dispatch._effective(state)
    recovery = state["recovery"]
    last = (recovery.get("attempts") or [attempt])[-1]
    project = terms.get("project")
    owner = terms.get("owner")
    if isinstance(project, str) and isinstance(owner, str):
        dispatch._restore_parent_link(
            project,
            state=state,
            worker=attempt.get("agent_id"),
            owner=owner,
        )
    token = state.get("delivery")
    source = terms["tasks"][token["task"] if token else attempt["work_key"][1]]
    proof = continuation._native(attempt, {"step": "session", "requireIdle": True})
    d._require(
        # The bridge admits a closed session only when Paseo marked it as finished.
        proof.get("status") in ("idle", "closed")
        and proof.get("session") == guidance._sha(recovery["session"])
        and (
            proof.get("input") == guidance._text(last["accepted_id"])
            or _hinted(attempt, terms["owner"], last["accepted_id"], proof.get("input"))
        )
        and proof.get("workspace_id") == source["workspace_id"]
        and (token or (proof.get("cwd") == source["cwd"] and not proof.get("error")))
        and all(
            proof.get(k) == attempt[k] for k in ("provider", "model", "mode", "effort")
        ),
        "writer_unsettled",
    )
    complete = proof.get("started") is True or proof.get("inert") is True
    if not complete and proof.get("provider") == "opencode" and proof.get("status") == "idle":
        raise d.Hold(
            "writer_unsettled",
            "If a background test woke this builder, check for stops and pending work. "
            "Only the original lead on an authorized open order may send a hint asking for "
            "the unchanged final commit. Wait for the reply and repeat this check.",
        )
    d._require(complete, "writer_unsettled")


def _supervisor(config):
    from .__main__ import _target, _watch_owner, watcher_setting

    machine, _, _ = _target(config)
    d._require(machine is not None)
    setting = watcher_setting(machine.config)
    d._require(setting)
    return _watch_owner(machine, *setting)


def witness(config, project, assignment):
    """Read native authority outside the result transaction, never on replay."""
    with d._snapshot(project) as db:
        if (
            db is None
            or not db.execute(
                "SELECT 1 FROM sqlite_master WHERE name='dispatch'"
            ).fetchone()
        ):
            return None
        if db.execute(
            "SELECT 1 FROM results WHERE assignment_id=?", (assignment,)
        ).fetchone():
            return None
        row = db.execute(
            """SELECT body FROM dispatch JOIN pins ON goal=goal_id WHERE assignment_id=?""",
            (assignment,),
        ).fetchone()
        if not row:
            return None
        state = json.loads(row[0])
        token = state.get("delivery") or {}
        target = _initial_target(project, state)
        if not target:
            return None
        identity, task = target
        record = d._read(identity, expected=token.get("terms_hash"), envelope=True)
        if task not in record.get("lifecycle", {}).get("initial_qa", {}):
            return None
    terms = record["terms"]
    ext = record["lifecycle"]
    owner = terms["owner"]
    d._require(
        terms["project"] == project and os.environ.get("PASEO_AGENT_ID") == owner
    )
    d._require(supervision.parent_identity(owner) == ext["parent_proof"])
    supervisor = _supervisor(config)
    _registered(
        supervisor._selected(),
        terms,
        supervisor,
        {"QA": ext["reviewers"]["QA"]["binding"]},
    )
    idle(state, terms)
    from . import reconciliation, verified_qa

    frozen = Path(ext["initial_qa"][task]["cwd"])
    revision = reconciliation._git(frozen, "rev-parse", "HEAD").decode().strip()
    verified_qa.checkout(frozen, revision)
    lifecycle._writer_checkout(lifecycle._workspace(record, task), revision, state)
    return guidance._hash([record, state])


def _initial_target(project, state):
    token = state.get("delivery")
    if token:
        if token.get("lifecycle") and not token.get("review"):
            return token["id"], token["task"]
    elif state.get("attempts"):
        from . import prior_writer
        return prior_writer.context(project, state)


def require_initial(db, state, fields, payload, live, *, project):
    """Only a sealed independent pass can support a writer's first positive result."""
    target = _initial_target(project, state)
    if not target:
        return
    identity, task = target
    ext = lifecycle.extension(identity, expected=(state.get("delivery") or {}).get("lifecycle"))
    if task in ext.get("prior_writers", {}):
        d._require(fields["executor"] == state["attempts"][-1]["agent_id"]
                   and fields["verifier"] != d._read(identity)["owner"], "missing_authority")
    if task not in ext.get("initial_qa", {}):
        return
    review = pending(
        db, identity, task, fields["assignment_id"], payload.get("revision")
    )
    goal = lifecycle.child_id(identity, review)
    row = db.execute(
        """
        SELECT d.body,p.assignment_id,r.evidence_hash FROM dispatch d
        JOIN pins p ON d.goal=p.goal_id JOIN results r USING(assignment_id)
        LEFT JOIN reassessments a USING(assignment_id)
        WHERE d.goal=? AND r.outcome='verified' AND a.assignment_id IS NULL
    """,
        (goal,),
    ).fetchone()
    d._require(row, "independent_revision_required")
    body, assignment, digest = row
    qa = json.loads(body)
    attempt = qa["attempts"][-1]
    path = Path(guidance._text(payload.get("initial_qa_receipt")))
    d._require(
        path.is_absolute()
        and qa["delivery"]["review"] == review
        and fields["verifier"] == attempt["agent_id"]
        and assignment == attempt["assignment_id"]
    )
    facts = lifecycle._receipt(path, assignment, digest, attempt["agent_id"])
    d._require(
        facts.get("verdict") == "pass"
        and facts.get("revision") == review["revision"]
        and facts.get("role") == "QA",
        "independent_revision_required",
    )
    lifecycle.verify_reply(qa, attempt, facts)
    d._require(
        live == guidance._hash([d._read(identity, envelope=True), state]),
        "goal_changed",
    )
    d.check(state)

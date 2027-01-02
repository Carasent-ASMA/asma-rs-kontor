"""Project operations on the standalone Kontor workflow pack."""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import sqlite3
import sys
from pathlib import Path

# An existing service can run the shipped file without an installed package
# or an import path inherited from the project.
if __name__ == "__main__" and not __package__:
    if not sys.flags.isolated or not sys.dont_write_bytecode:
        raise SystemExit("Run this entry point with -I -B.")
    sys.path.insert(0, str(Path(__file__).resolve(strict=True).parents[1]))
    from kontor_fleet.__main__ import main as entry

    raise SystemExit(entry())

from . import direct, dispatch, edit, guidance, watcher  # noqa: E402
from .apply import _reason, command, watcher_setting  # noqa: E402
from .tracking import SelectionError  # noqa: E402
from .project import (  # noqa: E402
    OtherConfiguration,
    Project,
    SelectionError,
    Unregistered,
    _fleet,
    _folder,
    _identity,
    _matches_local_snapshot,
    _regular,
    _same_folder,
    _yaml,
    enrolled,
    physical_folder,
)


def _config_path(value: str) -> Path:
    if not value:
        raise ValueError("--config-dir needs PATH.")
    return Path(value)


class _Once(argparse.Action):
    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest, None) is not None:
            raise argparse.ArgumentError(self, "Specify one selector.")
        setattr(namespace, self.dest, values)


def _commands() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="python -m kontor_fleet", description=__doc__, allow_abbrev=False)
    parser.add_argument("--config-dir", type=_config_path, action=_Once, help="Optional for apply, edit, goal, plan, quality and archive-check.")
    parser.add_argument("--project-key", action=_Once, help="Tracker project key; overrides the selected config folder's key.")
    commands = parser.add_subparsers(dest="action", required=True)
    archive = commands.add_parser("archive-check", allow_abbrev=False, help="Check Fleet obligations without archiving any session.")
    archive.add_argument("--lead", required=True, action=_Once)
    archive.add_argument("--agent", required=True, action="append")
    measures = commands.add_parser("quality", allow_abbrev=False, help="Read review effectiveness for this project.")
    measures.add_argument("view", choices=("report",))
    checkpoint = commands.add_parser("checkpoint", allow_abbrev=False, help="Manage one Direct owner checkpoint.")
    checkpoint.add_argument("--epic", required=True, action=_Once)
    checkpoint.add_argument("options", nargs=argparse.REMAINDER, metavar="operation")
    bind = commands.add_parser("bind", help="Enroll a project without changing its files.")
    sources = bind.add_mutually_exclusive_group()
    sources.add_argument("--repository", type=Path, help="Follow the approved Git branch.")
    sources.add_argument("--shared-fleet", type=Path, help="Use a shared local fleet file.")
    bind.add_argument("--branch", default="master")
    bind.add_argument(
        "--rebind",
        action="store_true",
        help="Explicitly replace an existing binding for the same project.",
    )
    show = commands.add_parser("show", help="Report the effective pin without exposing settings.")
    choice = show.add_mutually_exclusive_group()
    choice.add_argument("--teams", action="store_true", help="Inspect team bindings on the selected snapshot only.")
    choice.add_argument("--sync", action="store_true")
    choice.add_argument("--pin", help="Inspect a historical snapshot without activating it.")
    choice.add_argument("--worktree", type=Path, help="Check a same-project config override.")
    upgrade = commands.add_parser("defaults", help="Preview or apply compatible default updates.")
    upgrade.add_argument("--apply", action="store_true")
    change = commands.add_parser("apply", help="Activate the edited fleet in the local Kontor service.")
    change.add_argument("--yes", metavar="DIGEST", help="Approve exactly the change that an earlier run showed.")
    change.add_argument("--label", help="Also count the roles that this watcher still covers.")
    page = commands.add_parser("edit", help="Read the fleet or check and apply a Fleet page draft.")
    page.add_argument("--draft", metavar="-", help="Read one JSON draft from standard input.")
    page.add_argument("--yes", metavar="DIGEST", help="Apply exactly the checked draft with this approval.")
    tick = commands.add_parser("tick", help="Observe enrolled orphans from an existing watcher.")
    tick.add_argument("--label", help="Name the authorized watcher job.")
    authorize = commands.add_parser("authorize-recovery", help="Amend an existing stopped watcher.")
    authorize.add_argument("--label", help="Name the authorized watcher job.")
    authorize.add_argument("--standing-sha256", required=True)
    authorize.add_argument("--binding-key", required=True, action="append")
    goal = commands.add_parser("goal", allow_abbrev=False,
                               help="The visible goal of a lead chat. The operator approves it with one tap in Kontor.")
    steps = goal.add_subparsers(dest="step", required=True)
    steps.add_parser("limits", help="Show the selected project's word limit for a goal result.")
    find = steps.add_parser("status", help="Lead: show the goal, what it allows and the next step.")
    for name in ("epic", "task"):
        find.add_argument("--" + name, action=_Once, help="Also show which approval covers this task.")
    find.add_argument("--standalone", action="store_true", help="Look up --task on the Tickets desk without an epic.")
    offer = steps.add_parser("propose", help="Lead: suggest a goal or the smallest change needed. The operator decides on the goal card.")
    offer.add_argument("--name", action=_Once, help="A short name, at most 48 characters.")
    offer.add_argument("--result", action=_Once, help="What must be true at the end. Use - to read the result from standard input.")
    offer.add_argument("--merge", action=argparse.BooleanOptionalAction, help="The team may also merge.")
    places = offer.add_mutually_exclusive_group()
    places.add_argument("--release", metavar="WHERE", action=_Once,
                        help="Where the team may also release, in the operator's words: dev, stage, production, \"this Mac\".")
    places.add_argument("--no-release", dest="release", action="store_const", const=False, help="The team may not release.")
    offer.epilog = ("A new goal needs --name and --result and has no limit without --runs or --until. For a change give only the "
                    "fields that change. The current values take an open suggestion back.")
    bound = offer.add_mutually_exclusive_group()
    bound.add_argument("--runs", type=int, help="At most this many agent runs.")
    bound.add_argument("--until", help="End time in UTC, for example 2026-12-31T17:00:00Z.")
    bound.add_argument("--no-limit", action="store_true", help="Remove the limit.")
    offer.add_argument("--epic", action=_Once, help="Jira key of the epic, when there is one.")
    offer.add_argument("--why", action=_Once, help="Explain the blocked step and why the proposed change is enough.")
    say = steps.add_parser("say", help="Lead: tell the operator what happens now.")
    kinds = say.add_mutually_exclusive_group(required=True)
    kinds.add_argument("--now", help="What the team does now.")
    kinds.add_argument("--checking", help="What the independent tester checks now.")
    kinds.add_argument("--waiting", help="Evidence needed from a planned check. Give --task, --role and either --epic or --standalone.")
    say.add_argument("--standalone", action="store_true", help="Look up --task on the Tickets desk without an epic.")
    say.add_argument("--epic", action=_Once)
    say.add_argument("--task", action=_Once,
                     help="Scope --waiting or an acceptance question in --needs to one approved ticket.")
    say.add_argument("--after", type=int, help="Wait past the existing result sequence returned by this command.")
    say.add_argument("--recommend", action=_Once, help="With --needs, offer one editable reply and a brief reason. Never an approval.")
    say.add_argument("--handoff", action=_Once, help="With --needs, retire only a request to start the Goal in this new lead chat key.")
    say.add_argument("--role", choices=("QA", "AUD"), action=_Once)
    kinds.add_argument("--needs", help="Ask only the operator. A pending check continues independently.")
    steps.add_parser(
        "plan", help="Lead: name the work of the team inside the started goal.",
        epilog="The guide epic-orchestration/references/fleet-selection.md, section \"Work under the goal of the lead chat\", "
               "has a complete example of the file. Repeat the command with more tickets when the work grows.",
    ).add_argument("--order", type=Path, required=True, action=_Once,
                   help="Private JSON file with epic or ticket_topic, project_id, tasks, quality and optional per-task outcomes, or with audit for one older check.")
    finish = steps.add_parser("finish", help="Lead: the result is reached.")
    finish.add_argument("--result", required=True, action=_Once, help="One sentence: what is true now.")
    finish.add_argument("--check", type=Path, action="append", metavar="RECEIPT",
                        help="Receipt of an independent QA or audit PASS. Repeat it for each ticket and role. "
                             "Include observed target, journeys and any tracker confirmation in the sealed answer. "
                             "Missing evidence leaves the goal checking. Without receipts the operator confirms.")
    publication = steps.add_parser("publication", help="Publication tools only. Check the actual head or installed plugin.")
    source = publication.add_mutually_exclusive_group(required=True)
    source.add_argument("--title", action=_Once)
    source.add_argument("--plugin", action=_Once)
    publication.add_argument("--revision", action=_Once)
    gate = steps.add_parser("release-check", help="Verify the exact reviewed commit before merge or release.")
    for boundary in (gate, publication):
        boundary.add_argument("--repository", action=_Once, dest="publication_repository",
                              metavar="OWNER/REPO", help="Repository owner/name at publication.")
        boundary.add_argument("--source", action=_Once, type=Path, help="Actual source Git checkout.")
    gate.add_argument("--task", required=True, action=_Once)
    gate.add_argument("--revision", required=True, action=_Once)
    gate.add_argument("--check", required=True, action="append", metavar="RECEIPT")
    gate.add_argument("--destination", action=_Once, help="Exact approved destination. Omit only for merge.")
    restart = steps.add_parser("resume-worker", help="Request the operator’s decision about a worker interruption.")
    restart.add_argument("--worker", required=True, action=_Once)
    restart.add_argument("--task", required=True, action=_Once)
    tap = steps.add_parser("act", help="Kontor plugin only: save a tap of the operator.")
    tap.add_argument("--action", dest="tap", required=True, choices=(
        "save", "start", "decline", "accept", "keep", "pause", "resume", "stop", "done", "answered", "resume-worker", "hold-worker"))
    tap.add_argument("--version", type=int, help="The version of the goal the operator saw.")
    tap.add_argument("--draft", choices=("-",), help="Read the edited goal from standard input.")
    ping = steps.add_parser("remind", help="Kontor plugin only: count runs and remind a quiet lead.")
    ping.add_argument("--handoff", choices=("-",), action=_Once, help="Read a verified launch link from the plugin.")
    ping.add_argument("--received", help="Acknowledge a delivered dependency notice by its exact message ID.")
    ping.add_argument("--quiet", type=int, default=0, help="Seconds since the lead's last turn ended.")
    ping.add_argument("--archived", action="store_true")
    work = steps.add_parser("run", help="Kontor plugin only: carry out the waiting orders of a lead.")
    for step in (tap, ping, work):
        step.add_argument("--lead", required=True, action=_Once)
    roles = commands.add_parser("team", allow_abbrev=False, help="Inspect the original goal’s delegated roles and remaining allocation.")
    def target_scope(command):
        group = command.add_mutually_exclusive_group(required=True)
        group.add_argument("--epic", action=_Once)
        group.add_argument("--standalone", action="store_true", help="Use only the enrolled standalone ticket.")
        command.add_argument("--task", required=True, action=_Once)
    target_scope(roles)
    accept = commands.add_parser("accept", allow_abbrev=False, help="Validate this child's supervised delivery.")
    accept.add_argument("--goal", required=True, action=_Once)
    cycle = commands.add_parser("cycle", allow_abbrev=False, help="Prepare a delegated review without sending.")
    target_scope(cycle)
    cycle.add_argument("--role", choices=("QA", "AUD"), required=True, action=_Once)
    for name in ("brief", "bundle"):
        cycle.add_argument("--" + name, type=Path, required=True, action=_Once)
    source = cycle.add_mutually_exclusive_group(required=True)
    source.add_argument("--evidence", type=Path, action=_Once)
    source.add_argument("--pending-writer", action=_Once)
    finish = commands.add_parser("result", help="Record independent guidance evidence.")
    finish.add_argument("--result", type=Path, required=True)
    route = commands.add_parser("resolve", help="Select an eligible route without sending.")
    run = commands.add_parser("dispatch", help="Dispatch or observe one supervised direct task.")
    for p in (route, run):
        p.add_argument("--binding-key", required=True)
        p.add_argument("--host-file", type=Path)
        p.add_argument("--unavailable-account", action="append", default=[])
        p.add_argument("--excluded-vendor", action="append", default=[])
    route.add_argument("--assignment", type=Path, help="Inspect the assignment with --preflight, or request guidance.")
    route.add_argument("--placement", type=Path, help="Inspect an existing placement with --preflight.")
    route.add_argument("--workflow-pair", type=Path, help="Inspect workflow versions with --preflight.")
    mode = route.add_mutually_exclusive_group()
    mode.add_argument("--preflight", action="store_true",
                      help="Read the saved route without refreshing or issuing guidance.")
    mode.add_argument("--issue-guidance", action="store_true",
                       help="Pin a manual assignment after placement verification.")
    run.add_argument("--assignment", type=Path, required=True)
    run.add_argument("--placement", type=Path, required=True)
    run.add_argument("--observe", action="store_true")
    run.add_argument("--side-work", action="store_true", help="Small side work: do not set this chat's Jira key")
    run.add_argument("--supervise", action=argparse.BooleanOptionalAction, default=None)
    run.add_argument(
        "--guard-dispatch",
        action="store_true",
        help="Keep the initiating caller alive to recover a crashed local dispatcher.",
    )
    run.add_argument(
        "--record-acceptance",
        metavar="MESSAGE_ID",
        help="Record a proven reply to an orphaned guarded continuation without sending.",
    )
    run.add_argument(
        "--pin", help="Read an earlier admission for observation or evidence."
    )
    finish.add_argument("--pin", help="Verify evidence for the original snapshot.")
    run.add_argument("--label", help="Require enrollment with this authorized watcher.")
    recover = commands.add_parser("recover", help="Reconcile the installed watcher's enrolled work.")
    recover.add_argument("--digest", required=True)
    recover.add_argument("--label", help="Name the authorized watcher job.")
    plan = commands.add_parser(
        "plan",
        help="Validate and project plan dependency graphs.",
        description="Commands: validate, sync, render, export and check-changes.",
    )
    plan.add_argument("--config-dir", type=_config_path, action=_Once, dest="plan_config_dir")
    plan.add_argument("--project-key", action=_Once, dest="plan_project_key")
    plan.add_argument("options", nargs=argparse.REMAINDER, metavar="operation")
    return parser


def _plan_config_key(folder: Path) -> str:
    """Read only project.tracker.project_key from the selected config folder."""
    folder = _folder(_resolved_input(folder))
    entry = folder / "orchestration/orchestration.yml"
    if not entry.is_file():
        raise ValueError("selected config folder has no orchestration/orchestration.yml")
    document = _yaml(_regular(entry))
    project_block = document.get("project") if isinstance(document, dict) else None
    tracker = project_block.get("tracker") if isinstance(project_block, dict) else None
    key = tracker.get("project_key") if isinstance(tracker, dict) else None
    if not isinstance(key, str) or not key:
        raise ValueError("project.tracker.project_key is missing in the selected config folder")
    return key


def _plan_arguments(args: argparse.Namespace) -> tuple[list[str], str | None]:
    """Split plan options from the forwarded validator arguments."""
    options = list(args.options)
    for first, second in ((args.config_dir, args.plan_config_dir), (args.project_key, args.plan_project_key)):
        if first is not None and second is not None:
            raise ValueError("Specify one selector.")
    config_dir = args.config_dir or args.plan_config_dir
    project_key = args.project_key if args.project_key is not None else args.plan_project_key
    forwarded: list[str] = []
    help_requested = False
    index = 0
    while index < len(options):
        token = options[index]
        if token == "--":
            forwarded.extend(options[index:])
            break
        if token in ("-h", "--help"):
            help_requested = True
            forwarded.append(token)
            index += 1
            continue
        if token == "--config-dir" or token.startswith("--config-dir="):
            if config_dir is not None:
                raise ValueError("Specify one selector.")
            if token == "--config-dir":
                index += 1
                if index >= len(options):
                    raise ValueError("--config-dir needs PATH.")
                config_dir = _config_path(options[index])
            else:
                config_dir = _config_path(token.split("=", 1)[1])
            index += 1
            continue
        if token == "--project-key" or token.startswith("--project-key="):
            if project_key is not None:
                raise ValueError("Specify one selector.")
            if token == "--project-key":
                index += 1
                if index >= len(options):
                    raise ValueError("--project-key needs KEY.")
                project_key = options[index]
            else:
                project_key = token.split("=", 1)[1]
            index += 1
            continue
        forwarded.append(token)
        index += 1
    if help_requested:
        return forwarded, project_key
    if project_key is None:
        if config_dir is None:
            selected = os.environ.get("KONTOR_CONFIG_DIR")
            if selected and selected.strip():
                config_dir = Path(selected.strip())
        if config_dir is None:
            config_dir = enrolled()
        project_key = _plan_config_key(config_dir)
    return forwarded, project_key


def _run_plan(args: argparse.Namespace) -> int:
    forwarded, project_key = _plan_arguments(args)
    script = Path(__file__).resolve().with_name("plan_graph.py")
    spec = importlib.util.spec_from_file_location("kontor_plan_graph", script)
    if spec is None or spec.loader is None:
        raise ValueError("plan validator cannot be loaded")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    argv = ["--project-key", project_key] if project_key is not None else []
    previous = sys.argv
    sys.argv = [str(script), *argv, *forwarded]
    try:
        return module.main()
    finally:
        sys.argv = previous


def _target(config: Path) -> tuple[Project | None, bool, Path]:
    """Recognise the registered machine folder; every other chosen folder is one-off."""
    folder = _folder(config)
    try:
        physical = physical_folder(folder)
    except FileNotFoundError:
        return None, False, folder
    owner = Project.snapshot_owner(physical)
    if owner is not None:
        # Physical identity finds the owner. Consumers need the verified
        # owner's retained spelling of this exact revision, including older
        # snapshots; never substitute the latest selection.
        return owner, False, owner.retained(physical.name)
    try:
        project = Project(physical, create_state=False)
    except FileNotFoundError:
        return None, False, folder
    if not (project.record.exists() or project.record.is_symlink()):
        return None, False, folder
    try:
        project._profile()
    except OtherConfiguration:
        return None, False, folder
    return project, True, project.config


def _override_report(folder: Path) -> dict:
    return dict(
        project=_identity(folder),
        source="override",
        config_dir=str(folder),
        snapshot=None,
        shared_fleet=False,
        policy_hash=hashlib.sha256(_regular(_fleet(folder))).hexdigest(),
    )


def _selection(
    project: Project, pin: Path, *, require_sync: bool = False, with_replicas: bool = True
) -> dict:
    profile = project._profile()
    if profile.get("source") == "tracked":
        tracker = project.tracker()
        report = dict(tracker.selection_report(pin, True))
        source = report.get("source")
        if with_replicas and isinstance(source, str) and source.startswith("origin/"):
            replicas = tracker.sync_replicas(pin)
            realm = replicas.get("realm") if isinstance(replicas, dict) else None
            if require_sync and (
                not isinstance(replicas, dict)
                or replicas.get("status") == "held"
                or (isinstance(realm, dict) and realm.get("status") == "held")
            ):
                raise ValueError("Fleet replica sync held. Check fleet selection --sync.")
            report["replicas"] = replicas
        return report
    return dict(
        config_dir=str(pin),
        policy_hash=hashlib.sha256(_regular(_fleet(pin))).hexdigest(),
        source="saved",
    )


def _selection_changed(project: Project, pin: Path) -> bool:
    try:
        profile = project._profile()
        if profile.get("source") == "local":
            shared = Path(profile["shared_fleet"]) if "shared_fleet" in profile else None
            if not _matches_local_snapshot(project.config, shared, pin.name):
                return True
        return not _same_folder(project.selected(), pin)
    except (OSError, ValueError):
        return True


def _check_handoff(project: Project | None, own: bool, pin: Path, host: Path, route: dict) -> None:
    """Recheck the original proposal and host, never refreshing the selection."""
    if own and project is not None:
        if _selection_changed(project, pin):
            raise ValueError("selected config changed during guidance")
    try:
        current = hashlib.sha256(_regular(_fleet(pin))).hexdigest()
    except (OSError, ValueError):
        current = None
    if current != route.get("policy_hash"):
        raise ValueError("selected policy changed during guidance")
    try:
        watcher.check_handoff(pin, host, route)
    except ValueError as exc:
        try:
            changed = (
                host.is_symlink()
                or not host.is_file()
                or hashlib.sha256(host.read_bytes()).hexdigest() != route.get("host_hash")
            )
        except OSError:
            changed = True
        if changed:
            raise ValueError("selected host changed during guidance") from exc
        raise ValueError(
            "direct route is no longer valid. Resolve the assignment again."
        ) from exc


def _watch_owner(machine: Project, label: str, schema: str | None):
    source = machine if machine._profile()["source"] == "local" else machine.tracker()
    return watcher.Watcher(
        source,
        watcher.LaunchAgent(label, config=machine.config),
        schema=schema or watcher._SCHEMA,
    )


def _apply_owner(project: Project, label: str | None, folder: Path):
    if label is None:
        return None
    setting = watcher_setting(folder)
    schema = setting[1] if setting is not None else None
    return _watch_owner(project, label, schema)


def _resolved_input(path: Path | None) -> Path | None:
    """Resolve a relative CLI path once against this invocation's folder.

    Only a leading ``~`` component is expanded, using an absolute ``HOME``.
    Other leading ``~name`` spellings are refused. Machine aliases in ancestor
    directories are normalized while the final component is preserved so an
    explicit link is rejected just as in the Rust CLI.
    """
    if path is None:
        return None
    if not path.is_absolute() and path.parts and path.parts[0].startswith("~"):
        if path.parts[0] != "~":
            raise ValueError("Only ~ and ~/... home expansion is supported.")
        home = os.environ.get("HOME")
        if not home or not Path(home).is_absolute():
            raise ValueError("HOME must be an absolute path")
        path = Path(home, *path.parts[1:])
    absolute = path.absolute()
    if ".." in absolute.parts:
        # Check traversal before realpath can erase a missing component.
        traversed = absolute if absolute.name == ".." else absolute.parent
        traversed.stat()
    if absolute.name == "..":
        return absolute.resolve(strict=True)
    return absolute.parent.resolve() / absolute.name


def run(args: argparse.Namespace):
    args.config_dir = _resolved_input(args.config_dir)
    args.repository = _resolved_input(getattr(args, "repository", None))
    args.shared_fleet = _resolved_input(getattr(args, "shared_fleet", None))
    observe = getattr(args, "observe", False)
    guarded = getattr(args, "guard_dispatch", False)
    if guarded and (observe or args.label is not None or args.pin is not None):
        raise ValueError("Foreground protection requires a new standalone assignment.")
    acceptance = getattr(args, "record_acceptance", None)
    if acceptance is not None:
        if not acceptance.strip() or guarded or observe or args.label is not None:
            raise ValueError(
                "Recording a guarded receipt is a separate local operation."
            )
    guessed = args.config_dir is None
    if guessed:
        try:
            args.config_dir = enrolled()
        except Unregistered:
            if args.action == "bind":
                raise SelectionError(
                    "no project config folder to bind: run `kontor fleet bind --config-dir <path>`"
                ) from None
            raise
    if args.action == "archive-check":
        from . import archive_check
        return archive_check.report(guidance._config(args.config_dir)[0], args.lead, args.agent)
    if args.action == "quality":
        from . import quality
        return quality.report(guidance._config(args.config_dir)[0])
    if args.action == "edit":
        if args.yes is not None and args.draft is None:
            raise ValueError("A draft is required with --yes.")
        if args.draft is not None:
            if args.draft != "-":
                return {"status": "held", "operation": "edit",
                        "reason": "Read the draft from standard input with --draft -."}
            try:
                payload = json.load(sys.stdin)
            except (ValueError, OSError):
                return {"status": "held", "operation": "edit", "reason": "Expected a fleet draft."}
            return edit.command(args.config_dir, payload, approval=args.yes)
        return edit.read(args.config_dir)
    if args.action == "apply":
        project = Project(args.config_dir, create_state=False)
        if guessed:
            print(f"Folder: {project.config}", file=sys.stderr)
        owner = _apply_owner(project, args.label, args.config_dir)

        def show(line):
            print(line, file=sys.stderr)

        def ask(question):
            print(question, "[y/N]", end=" ", file=sys.stderr, flush=True)
            return sys.stdin.readline().strip().lower() in ("y", "yes")

        return command(
            args.config_dir,
            approval=args.yes,
            owner=owner,
            show=show,
            ask=ask if sys.stdin.isatty() else None,
        )
    if args.action == "bind":
        if args.branch != "master" and not args.repository:
            raise ValueError("Branch requires a repository.")
        project = Project(args.config_dir, create_state=True)
        pin = project.bind(
            repo=args.repository,
            branch=args.branch,
            shared=args.shared_fleet,
            rebind=getattr(args, "rebind", False),
        )
        return project.report(pin)
    if args.action == "defaults":
        from .defaults import update

        project = Project(args.config_dir, create_state=True)
        source = project._profile()
        if args.apply and source["source"] != "local":
            raise ValueError("Update tracked defaults through a reviewed source change.")
        return update(project.config, project.state / "defaults.json", apply=args.apply)

    machine, own, folder = _target(args.config_dir)
    snapshot = machine is not None and not own
    target = machine if own else None
    config = machine.config if machine is not None else folder
    if args.action == "show":
        if args.teams:
            if target is None:
                raise ValueError("Inspect teams from the registered project.")
            pin = target.selected()
            report = dict(target.report(pin), **direct.team_choices(pin))
            if target.selected() != pin:
                raise ValueError("The selected snapshot changed.")
            return report
        if args.worktree:
            if target is not None:
                other = Project(args.worktree, create_state=False)
                if other.identity != target.identity:
                    raise ValueError("Wrong project.")
                return dict(target.report(other.config), source="worktree", snapshot=None)
            other = _folder(args.worktree)
            if _identity(other) != _identity(folder):
                raise ValueError("Wrong project.")
            result = _override_report(other)
            result.update(source="worktree", snapshot=None)
            return result
        if target is None:
            if args.pin:
                raise ValueError("A chosen folder has no retained snapshots.")
            return _override_report(folder)
        if args.pin:
            pin = target.retained(args.pin)
        elif args.sync:
            pin = target.current(force=True)
        else:
            pin = target.selected()
        result = dict(target.report(pin))
        if not args.pin and target._profile().get("source") == "tracked":
            report = _selection(target, pin, require_sync=False, with_replicas=args.sync)
            if "revision" in report:
                result["revision"] = report.get("revision")
                result["checked"] = report.get("checked")
            if "replicas" in report:
                result["replicas"] = report["replicas"]
        return result
    if args.action in ("recover", "tick", "authorize-recovery"):
        if target is None and (not snapshot or args.action == "tick"):
            raise ValueError("This folder is not a registered project.")
        setting = watcher_setting(config)
        named_label, schema = setting if setting is not None else (None, None)
        label = args.label if args.label is not None else named_label
        if label is None:
            raise ValueError("The project settings name no watcher label.")
        owner = _watch_owner(machine, label, schema)
        if args.action == "tick":
            return owner.tick()
        pin = folder if snapshot else target.selected()
        if args.action == "recover":
            return owner.recover(pin, args.digest)
        return owner.authorize(pin, args.standing_sha256, tuple(args.binding_key))
    if args.action == "goal":
        from . import lead_goal

        if args.step in ("say", "status"):
            if args.standalone:
                if (args.epic is not None or not args.task or not lead_goal._KEY.fullmatch(args.task)
                        or args.step == "say" and args.waiting is None):
                    raise ValueError("Use --standalone with --task and no --epic for status or say --waiting.")
                from .delivery import ticket_scope
                args.epic = ticket_scope(args.task)
            elif args.epic and not lead_goal._KEY.fullmatch(args.epic):
                raise ValueError("Use a Jira epic key or --standalone with --task.")
        if args.step == "propose":
            if args.result == "-":
                args.result = sys.stdin.read(lead_goal.RESULT_BYTES + 1)
                if len(args.result) > lead_goal.RESULT_BYTES:
                    raise ValueError("Keep the result within 512 KiB of UTF-8 text.")
            draft = {key: getattr(args, key) for key in ("name", "result", "merge", "release") if getattr(args, key) is not None}
            if args.runs is not None or args.until or args.no_limit:
                draft["limit"] = None if args.no_limit else dict(until=args.until) if args.until else dict(runs=args.runs)
            return lead_goal.submit("propose", dict(epic=args.epic, why=args.why, draft=draft))
        if args.step == "say":
            if args.needs and args.task and not any((args.epic, args.role, args.handoff)) and args.after is None:
                return lead_goal.submit("say", dict(kind="needs", text=args.needs, task=args.task,
                    **({"recommendation": args.recommend} if args.recommend is not None else {})))
            if args.recommend is not None:
                if not args.needs or args.handoff is not None or any((args.epic, args.task, args.role)) or args.after is not None:
                    raise ValueError("Use --recommend only with a direct question in --needs.")
                return lead_goal.submit("say", dict(kind="needs", text=args.needs, recommendation=args.recommend))
            if args.handoff is not None:
                if not args.needs or any((args.epic, args.task, args.role)) or args.after is not None:
                    raise ValueError("Use --handoff KEY only with --needs for a request to start the other Goal.")
                return lead_goal.submit("say", dict(kind="needs", text=args.needs, handoff=args.handoff))
            if args.waiting is not None:
                return lead_goal.submit("say", dict(kind="waiting", text=args.waiting, epic=args.epic, task=args.task, role=args.role, after=args.after))
            if any((args.epic, args.task, args.role)) or args.after is not None:
                raise ValueError("Use --epic, --task and --role only with --waiting.")
            kind = "working" if args.now else "checking" if args.checking else "needs"
            return lead_goal.submit("say", dict(kind=kind, text=args.now or args.checking or args.needs))
        if args.step == "resume-worker":
            return lead_goal.submit("resume-worker", dict(task=args.task, worker=args.worker))
        if args.step == "finish":
            return lead_goal.submit("finish", dict(text=args.result, check=[str(path.resolve()) for path in args.check or []]))
        if args.step == "plan":
            return lead_goal.submit("plan", guidance._json(args.order)[0])
        setting = watcher_setting(config) if machine is not None else None
        if not setting:
            raise ValueError("Require a registered project and its selected watcher.")
        owner = _watch_owner(machine, *setting)
        if args.step == "limits":
            return dict(status="ready", resultMaxWords=lead_goal.goal_body_word_limit(owner))
        if args.step == "publication":
            from . import publication
            return publication.check(owner, args.title, args.revision, args.plugin,
                                     repository=args.publication_repository, source=args.source)
        if args.step == "release-check":
            return lead_goal.release_check(owner, args.task, args.revision, args.check, args.destination,
                                           repository=args.publication_repository, source=args.source)
        if args.step == "status":
            return lead_goal.status(owner, args.epic, args.task)
        if args.step == "run":
            return lead_goal.run(args.lead, owner)
        if args.step == "remind":
            return lead_goal.remind(args.lead, owner, quiet=args.quiet, archived=args.archived, received=args.received,
                                    handoff=json.load(sys.stdin) if args.handoff else None)
        return lead_goal.act(args.lead, args.tap, owner, version=args.version,
                             draft=json.load(sys.stdin) if args.draft else None)
    if args.action in ("team", "cycle") and args.standalone:
        from .delivery import ticket_scope
        args.epic = ticket_scope(args.task)
    if args.action in ("accept", "team"):
        from .delegation import accept

        setting = watcher_setting(config) if machine is not None else None
        if not setting:
            raise ValueError("Require a registered project and its selected watcher.")
        owner = _watch_owner(machine, *setting)
        pin = target.selected() if target else folder
        if args.action == "team":
            from .team import inspect

            return inspect(pin, args.epic, args.task, owner)
        return accept(pin, args.goal, owner)
    if args.action == "cycle":
        from .lifecycle import cycle

        return cycle(target.selected() if target else folder, args.epic, args.task, args.role,
                     args.brief, args.bundle, args.evidence, pending_writer=args.pending_writer)
    if args.action == "result":
        if target is None:
            if args.pin:
                raise ValueError("A chosen folder has no retained snapshots.")
            return guidance.record(folder, args.result)
        pin = target.retained(args.pin) if args.pin else target.selected()
        return guidance.record(pin, args.result)
    host = args.host_file or config / "host.yml"
    unavailable = tuple(args.unavailable_account)
    excluded = tuple(args.excluded_vendor)
    if args.action == "resolve":
        if args.preflight:
            from .preflight import inspect

            return inspect(target.selected if target is not None else lambda: folder,
                           host, args.binding_key, unavailable, excluded,
                           args.assignment, args.placement, args.workflow_pair)
        if target is not None:
            pin = target.current(force=True)
            selection = _selection(target, pin, require_sync=args.assignment is not None)
        else:
            pin = folder
            selection = dict(
                config_dir=str(folder),
                policy_hash=hashlib.sha256(_regular(_fleet(folder))).hexdigest(),
                source="override",
            )
        route = direct.resolve_direct(
            pin,
            host,
            args.binding_key,
            unavailable_accounts=unavailable,
            excluded_vendors=excluded,
        )
        if selection.get("policy_hash") != route.get("policy_hash"):
            raise ValueError("selected policy changed during resolution")
        try:
            current = hashlib.sha256(_regular(_fleet(pin))).hexdigest()
        except (OSError, ValueError):
            current = None
        if current != route.get("policy_hash"):
            raise ValueError("selected policy changed before handoff")
        proposal = dict(selection)
        proposal.update(route)
        if args.issue_guidance and args.assignment is None:
            raise ValueError("--issue-guidance requires --assignment")
        if args.assignment is not None:
            proposal["guidance"] = dispatch.direct_guidance(
                pin, route, args.assignment, issue=args.issue_guidance
            )
            _check_handoff(target, own, pin, host, route)
        return proposal

    if acceptance is not None:
        from .foreground import record_acceptance

        if target is None:
            raise ValueError("Recording a guarded receipt requires a registered project.")
        pin = target.retained(args.pin) if args.pin else target.selected()
        return record_acceptance(
            target,
            acceptance,
            pin,
            host,
            args.binding_key,
            args.assignment,
            args.placement,
            unavailable,
            excluded,
        )

    if guarded:
        from .foreground import run as protect

        if target is None:
            raise ValueError("Foreground protection requires a registered project.")
        pin = target.retained(args.pin) if args.pin else target.current(force=True)
        result = protect(
            target,
            pin,
            host,
            args.binding_key,
            args.assignment,
            args.placement,
            unavailable,
            excluded,
            **({"side_work": True} if args.side_work else {}),
        )
        return dict(result, snapshot=pin.name)

    if args.action == "dispatch":
        selection, resumed = None, False
        if args.observe:
            if args.pin:
                if target is None:
                    raise ValueError("A chosen folder has no retained snapshots.")
                pin = target.retained(args.pin)
            else:
                pin = target.selected() if target is not None else folder
            supervise = False
            label, schema = args.label, None
        else:
            if args.pin:
                raise ValueError("A historical snapshot cannot grant a new dispatch.")
            if target is not None:
                pin = target.current(force=True)
                selection = _selection(target, pin, require_sync=True)
                # Running work keeps the settings it started with, as in the watcher's sweep.
                goal = direct._mapping(guidance._json(args.assignment)[0]).get("goal_id")
                started = dispatch._started_config(target.identity, goal)
                if started not in (None, str(pin)):
                    pin, resumed = target.retained(Path(started).name), True
            else:
                pin = folder
            setting = watcher_setting(config) if machine is not None else None
            named_label, schema = setting if setting is not None else (None, None)
            label = args.label if args.label is not None else named_label
            if args.supervise is not None:
                supervise = bool(args.supervise)
            else:
                supervise = label is not None
        explicit_label = args.label is not None
        owner = None
        watch_reason = None
        grant_seen = False
        if not args.observe and supervise and label is None:
            watch_reason = watcher.NO_WATCHER
        if not args.observe and supervise and label is not None and machine is not None:
            owner = _watch_owner(machine, label, schema)
        if owner is not None:
            def registration(selected, binding):
                nonlocal grant_seen, watch_reason
                token = owner.registration(selected, binding, host, **({"retained": True} if resumed else {}))
                if token:
                    grant_seen = True
                else:
                    try:
                        watch_reason = owner.unwatched_reason(selected, binding, host)
                    except Exception:
                        watch_reason = watcher.WATCH_UNUSABLE
                return token
        else:
            registration = None

        def check(selected, host_file, route):
            # A new route or message still needs the fleet that is selected now.
            if resumed and _regular(_fleet(target.selected())) != _regular(_fleet(selected)):
                raise ValueError("selected policy changed during guidance")
            _check_handoff(target, own and not resumed, selected, host_file, route)

        require_watch = explicit_label and supervise and not args.observe
        try:
            receipt = dispatch.dispatch(
                pin,
                host,
                args.binding_key,
                args.assignment,
                args.placement,
                unavailable,
                excluded,
                check,
                observe=args.observe,
                supervise=supervise,
                watch_grant=registration,
                require_watch=require_watch,
                side_work=args.side_work,
            )
        except ValueError as error:
            if (
                require_watch
                and watch_reason is not None
                and not grant_seen
                and str(error) in {
                    "Missing watcher grant or verified parent.",
                    "Missing watcher grant for supervised dispatch; nothing was started.",
                }
            ):
                reason = watch_reason[0].upper() + watch_reason[1:] + "."
                raise ValueError(f"{reason} Nothing was started.") from None
            raise
        if supervise and not args.observe and not grant_seen:
            reason = watch_reason
            if reason is None:
                if label is None:
                    reason = watcher.NO_WATCHER
                elif owner is not None:
                    try:
                        reason = owner.unwatched_reason(pin, args.binding_key, host)
                    except Exception:
                        reason = watcher.WATCH_UNUSABLE
                else:
                    reason = watcher.WATCH_UNUSABLE
            print(
                f"Warning: {reason}; dispatch continues without supervision.",
                file=sys.stderr,
            )
        answer = dict(receipt, snapshot=pin.name, config_dir=str(pin))
        if selection is not None and "replicas" in selection:
            answer["replicas"] = selection["replicas"]
        return answer
    raise ValueError("Unknown command.")


def main() -> int:
    parser = _commands()
    args = parser.parse_args()
    if args.action == "resolve":
        if (args.placement or args.workflow_pair) and not args.preflight:
            parser.error("--placement and --workflow-pair require --preflight")
        if args.placement and not args.assignment:
            parser.error("--placement requires --assignment")
    # Only a person who can answer reads plain text. Anything else gets the result.
    person = args.action == "apply" and sys.stdin.isatty() and sys.stdout.isatty()
    if args.config_dir is None and args.action != "plan":
        selected = os.environ.get("KONTOR_CONFIG_DIR", "").strip()
        if selected:
            args.config_dir = Path(selected)
    try:
        args.config_dir = _resolved_input(args.config_dir)
    except (OSError, ValueError) as error:
        print(_reason(error), file=sys.stderr)
        return 1
    if args.action == "plan":
        try:
            return _run_plan(args)
        except (ValueError, OSError) as error:
            print(_reason(error), file=sys.stderr)
            return 1
    try:
        if (
            args.config_dir is None
            and args.action == "bind"
            and sys.stdin.isatty()
            and sys.stderr.isatty()
        ):
            try:
                args.config_dir = enrolled()
            except Unregistered:
                sys.stderr.write("Project configuration folder: ")
                sys.stderr.flush()
                answer = sys.stdin.readline().strip()
                if answer:
                    args.config_dir = _resolved_input(Path(answer))
        if args.action == "checkpoint":
            from . import tpm_supervision
            from .project_checkpoint import Scope

            if args.config_dir is None:
                args.config_dir = enrolled()
            return tpm_supervision.main(args.options, scope=Scope(args.config_dir, args.epic))
        result = run(args)
    except (ValueError, KeyError, OSError, sqlite3.Error, direct.yaml.YAMLError) as error:
        reason = _reason(error)
        held = {"status": "held", "operation": args.action}
        if args.action in ("apply", "edit", "goal") or isinstance(error, (guidance.LedgerError, dispatch.OrderIOError)):
            held["reason"] = reason
        if args.action == "result" and isinstance(error, dispatch.delivery.Hold):
            held.update(error.fact)
        if args.action == "goal":
            # A person can read this after a tap.
            held["action"] = ("Check the order file: " if args.step == "plan" and not isinstance(error, SelectionError)
                              else "Kontor Fleet is not ready for goals on this computer: ") + reason
            held.update(getattr(error, "fact", {}))
        print(reason, file=sys.stderr)
        if person:
            return 1
        print(json.dumps(held))
        return 1
    if person:
        if result["status"] == "cancelled":
            print("Nothing was changed.", file=sys.stderr)
        return 0
    print(json.dumps(result, sort_keys=args.action != "edit"))
    rows = result if isinstance(result, list) else [result]
    return int(any(isinstance(row, dict) and row.get("status") == "held" for row in rows))


if __name__ == "__main__":
    raise SystemExit(main())

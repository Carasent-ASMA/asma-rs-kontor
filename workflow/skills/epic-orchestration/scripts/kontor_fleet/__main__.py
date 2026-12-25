"""Project operations on the standalone Kontor workflow pack."""

from __future__ import annotations

import argparse
import json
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

from . import direct, dispatch, guidance, watcher  # noqa: E402
from .apply import _reason, command  # noqa: E402
from .project import Project, _identity, enrolled  # noqa: E402


class _Once(argparse.Action):
    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest, None) is not None:
            raise argparse.ArgumentError(self, "Specify one selector.")
        setattr(namespace, self.dest, values)


def _commands() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="python -m kontor_fleet", description=__doc__, allow_abbrev=False)
    parser.add_argument("--config-dir", type=Path, action=_Once, help="Required, except for apply.")
    commands = parser.add_subparsers(dest="action", required=True)
    checkpoint = commands.add_parser("checkpoint", allow_abbrev=False, help="Manage one Direct owner checkpoint.")
    checkpoint.add_argument("--epic", required=True, action=_Once)
    checkpoint.add_argument("options", nargs=argparse.REMAINDER, metavar="operation")
    bind = commands.add_parser("bind", help="Enroll a project without changing its files.")
    sources = bind.add_mutually_exclusive_group()
    sources.add_argument("--repository", type=Path, help="Follow the approved Git branch.")
    sources.add_argument("--shared-fleet", type=Path, help="Use a shared local fleet file.")
    bind.add_argument("--branch", default="master")
    show = commands.add_parser("show", help="Report the effective pin without exposing settings.")
    choice = show.add_mutually_exclusive_group()
    choice.add_argument("--sync", action="store_true")
    choice.add_argument("--pin", help="Inspect a historical snapshot without activating it.")
    choice.add_argument("--worktree", type=Path, help="Check a same-project config override.")
    upgrade = commands.add_parser("defaults", help="Preview or apply compatible default updates.")
    upgrade.add_argument("--apply", action="store_true")
    change = commands.add_parser("apply", help="Activate the edited fleet in the local Kontor service.")
    change.add_argument("--yes", metavar="DIGEST", help="Approve exactly the change that an earlier run showed.")
    change.add_argument("--label", help="Also count the roles that this watcher still covers.")
    tick = commands.add_parser("tick", help="Observe enrolled orphans from an existing watcher.")
    tick.add_argument("--label", required=True)
    authorize = commands.add_parser("authorize-recovery", help="Amend an existing stopped watcher.")
    authorize.add_argument("--label", required=True)
    authorize.add_argument("--standing-sha256", required=True)
    authorize.add_argument("--binding-key", required=True, action="append")
    finish = commands.add_parser("result", help="Record independent guidance evidence.")
    finish.add_argument("--result", type=Path, required=True)
    route = commands.add_parser("resolve", help="Select an eligible route without sending.")
    run = commands.add_parser("dispatch", help="Dispatch or observe one supervised direct task.")
    for p in (route, run):
        p.add_argument("--binding-key", required=True)
        p.add_argument("--host-file", type=Path)
        p.add_argument("--unavailable-account", action="append", default=[])
        p.add_argument("--excluded-vendor", action="append", default=[])
    run.add_argument("--assignment", type=Path, required=True)
    run.add_argument("--placement", type=Path, required=True)
    run.add_argument("--observe", action="store_true")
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
    return parser


def run(args: argparse.Namespace):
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
        args.config_dir = enrolled()
    project = Project(
        args.config_dir,
        create_state=(
            not observe
            and acceptance is None
            and args.action not in ("tick", "authorize-recovery", "apply")
        ),
    )
    if guessed:
        print(f"Folder: {project.config}", file=sys.stderr)
    if args.action == "bind":
        if args.branch != "master" and not args.repository:
            raise ValueError("Branch requires a repository.")
        pin = project.bind(repo=args.repository, branch=args.branch, shared=args.shared_fleet)
        return project.report(pin)
    if args.action == "show":
        if args.worktree:
            other = Project(args.worktree)
            if other.identity != project.identity:
                raise ValueError("Wrong project.")
            return dict(project.report(other.config), source="worktree", snapshot=None)
        pin = project.retained(args.pin) if args.pin else project.current(force=args.sync)
        return project.report(pin)
    if args.action == "defaults":
        from .defaults import update

        source = project._profile()
        if args.apply and source["source"] != "local":
            raise ValueError("Update tracked defaults through a reviewed source change.")
        return update(project.config, project.state / "defaults.json", apply=args.apply)
    owner = None
    if getattr(args, "label", None) is not None and not observe:
        source = project if project._profile()["source"] == "local" else project.tracker()
        owner = watcher.Watcher(source, watcher.LaunchAgent(args.label, config=args.config_dir))
    if args.action == "tick":
        return owner.tick()
    if args.action == "apply":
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
    if getattr(args, "pin", None):
        if args.action != "result" and not observe and acceptance is None:
            raise ValueError("A historical snapshot cannot grant a new dispatch.")
        pin = project.retained(args.pin)
    elif observe or acceptance is not None or (
        args.action == "authorize-recovery" and project._profile()["source"] == "local"
    ):
        pin = project.selected()
    else:
        pin = project.current(force=True)
    if args.action == "authorize-recovery":
        return owner.authorize(pin, args.standing_sha256, tuple(args.binding_key))
    if args.action == "result":
        return guidance.record(pin, args.result)
    host = args.host_file or project.config / "host.yml"
    unavailable = tuple(args.unavailable_account)
    excluded = tuple(args.excluded_vendor)
    if args.action == "resolve":
        return direct.resolve_direct(
            pin,
            host,
            args.binding_key,
            unavailable_accounts=unavailable,
            excluded_vendors=excluded,
        )

    if acceptance is not None:
        from .foreground import record_acceptance

        return record_acceptance(
            project,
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

        result = protect(
            project,
            pin,
            host,
            args.binding_key,
            args.assignment,
            args.placement,
            unavailable,
            excluded,
        )
        return dict(result, snapshot=pin.name)

    def before_effect(selected, machine, route):
        if project.current() != selected or _identity(selected) != project.identity:
            raise ValueError("Selection moved before delivery.")
        watcher.check_handoff(selected, machine, route)

    def registration(selected, binding):
        return owner.registration(selected, binding, host)

    receipt = dispatch.dispatch(
        pin,
        host,
        args.binding_key,
        args.assignment,
        args.placement,
        unavailable,
        excluded,
        before_effect,
        observe=args.observe,
        supervise=not args.observe,
        watch_grant=registration if owner else None,
        require_watch=owner is not None,
    )
    return dict(receipt, snapshot=pin.name)


def main() -> int:
    parser = _commands()
    args = parser.parse_args()
    # Only a person who can answer reads plain text. Anything else gets the result.
    person = args.action == "apply" and sys.stdin.isatty() and sys.stdout.isatty()
    if args.config_dir is None and args.action != "apply":
        parser.error("the following arguments are required: --config-dir")
    try:
        if args.action == "checkpoint":
            from . import tpm_supervision
            from .project_checkpoint import Scope

            return tpm_supervision.main(args.options, scope=Scope(args.config_dir, args.epic))
        result = run(args)
    except (ValueError, KeyError, OSError, sqlite3.Error, direct.yaml.YAMLError) as error:
        held = {"status": "held", "operation": args.action}
        if args.action == "apply":
            held["reason"] = _reason(error)
        if person:
            print(held["reason"], file=sys.stderr)
            return 1
        print(json.dumps(held))
        return 1
    if person:
        if result["status"] == "cancelled":
            print("Nothing was changed.", file=sys.stderr)
        return 0
    print(json.dumps(result, sort_keys=True))
    rows = result if isinstance(result, list) else [result]
    return int(any(isinstance(row, dict) and row.get("status") == "held" for row in rows))


if __name__ == "__main__":
    raise SystemExit(main())

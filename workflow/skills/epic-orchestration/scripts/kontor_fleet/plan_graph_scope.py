"""Milestone-scoped launch check behind ``plan_graph.py validate --tasks``.

A leaf module: it never imports plan_graph, whose caller passes its own
require() in, so every refusal stays one GraphError whether plan_graph runs
as a script or is imported.

@see create-implementation-plan/references/plan-graph-contract.md
  — milestone-scoped launch check
"""

from __future__ import annotations

import argparse
from collections.abc import Callable
import hashlib
from pathlib import Path
import re


Require = Callable[[bool, str], None]
FRONTMATTER = re.compile(r"\A---\r?\n(.*?)\r?\n---(?:\r?\n|$)", re.DOTALL)
TASKS_HELP = (
    "milestone plan only: comma-separated task IDs whose depends_on "
    "closure, with the epic, must be bound (needs --require-bindings)"
)


def frontmatter_values(text: str, key: str) -> list[str] | None:
    """Return every value of one top-level frontmatter key, sans comment.

    None means the text has no frontmatter at all.
    """
    frontmatter = FRONTMATTER.match(text)
    if frontmatter is None:
        return None
    values = re.findall(
        rf"^{key}:[ \t]*([^\n]*)$", frontmatter[1], re.MULTILINE
    )
    return [value.split("#", 1)[0].strip() for value in values]


def parse(args: argparse.Namespace, require: Require) -> list[str] | None:
    """Read --tasks; a scope needs launch bindings and exactly one plan."""
    if args.tasks is None:
        return None
    # ponytail: an empty item is refused later as an unknown task ID.
    scope = [item.strip() for item in args.tasks.split(",")]
    require(len(scope) == len(set(scope)), "--tasks: duplicate task ID")
    require(args.require_bindings, "--tasks requires --require-bindings")
    require(len(args.plans) == 1, "--tasks scopes exactly one plan")
    return sorted(scope)


def dependency_closure(nodes: dict, scope: list[str]) -> set[str]:
    """Return the scope plus every transitive depends_on prerequisite."""
    closure: set[str] = set()
    stack = list(scope)
    while stack:
        key = stack.pop()
        if key not in closure:
            closure.add(key)
            stack.extend(nodes[key]["depends_on"])
    return closure


def launch_rows(
    graph: dict, text: str, scope: list[str] | None, require: Require
) -> list[tuple[str, dict]]:
    """Return the epic and the scope's closure, the rows a scope must bind.

    No scope returns nothing. A scope needs exactly one delivery_strategy:
    milestone and known task IDs; rows outside its closure stay optional.
    """
    if scope is None:
        return []
    require(
        frontmatter_values(text, "delivery_strategy") == ["milestone"],
        "--tasks requires exactly one delivery_strategy: milestone",
    )
    nodes = {task["id"]: task for task in graph["tasks"]}
    unknown = sorted(set(scope) - set(nodes))
    require(not unknown, f"--tasks: unknown task IDs: {unknown}")
    closure = sorted(dependency_closure(nodes, scope))
    return [("epic", graph["epic"]), *((key, nodes[key]) for key in closure)]


def pass_line(
    path: Path, text: str, graph: dict, scope: list[str] | None
) -> str:
    """Format the validate receipt; a scope adds closure and unbound count."""
    digest = hashlib.sha256(text.encode()).hexdigest()
    if scope is None:
        return f"PASS {path}: {len(graph['tasks'])} tasks; sha256={digest}"
    nodes = {task["id"]: task for task in graph["tasks"]}
    closure = dependency_closure(nodes, scope)
    # kontor-governed is the legacy alias of kontor.
    governed = frontmatter_values(text, "orchestration") in (
        ["kontor"], ["kontor-governed"]
    )
    unbound = sum(
        1
        for key, task in nodes.items()
        if key not in closure
        and (task["jira"] is None or (governed and task["kontor_id"] is None))
    )
    deps = ",".join(sorted(closure - set(scope))) or "none"
    return (
        f"PASS launch-ready scope={','.join(scope)} deps={deps} {path}: "
        f"{len(nodes)} tasks; {unbound} rows outside scope unbound; "
        f"sha256={digest}"
    )

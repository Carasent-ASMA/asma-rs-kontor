#!/usr/bin/env python3
"""Validate and project the versioned graph embedded in a plan.

Only stdlib is needed. JSON is the authored source; waves and binding views
are derived. Nothing here grants scheduling readiness or changes live state.
"""

from __future__ import annotations

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import plan_graph_scope as scoped  # noqa: E402  (sibling, not on path)


SECTION = "### 2.5 Dependency Graph and Waves"
START = "<!-- plan-graph:derived:start -->"
END = "<!-- plan-graph:derived:end -->"
TASK_ID = re.compile(r"[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)*-[0-9]+\Z")
PROJECT_KEY = ""
JIRA = re.compile(r"(?!)")
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})([^\n]*)$")


class GraphError(ValueError):
    """A plan's dependency contract is not valid."""


def require(condition: bool, message: str) -> None:
    """Reject an invalid graph with an actionable message."""
    if not condition:
        raise GraphError(message)


def configure(project_key: str) -> None:
    """Bind the project key whose tracker identifiers bindings may use."""
    global PROJECT_KEY, JIRA
    require(
        bool(re.fullmatch(r"[A-Z][A-Z0-9]*", project_key)),
        "--project-key must use upper-case letters and digits",
    )
    PROJECT_KEY = project_key
    JIRA = re.compile(rf"{re.escape(project_key)}-[1-9][0-9]*\Z")


class Once(argparse.Action):
    """Refuse a second value: a caller that fixes the key must not be overruled."""

    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest) is not None:
            parser.error(f"{option_string} was given twice")
        setattr(namespace, self.dest, values)


def unique_object(pairs: list[tuple[str, object]]) -> dict:
    """Do not let JSON's usual last-key-wins behavior hide graph errors."""
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def exact_keys(value: object, keys: set[str], where: str) -> None:
    """Reject absent or misspelled fields, including authored waves."""
    require(isinstance(value, dict), f"{where}: expected object")
    require(
        set(value) == keys,
        f"{where}: expected exactly {', '.join(sorted(keys))}",
    )


def single_line(value: object, where: str) -> None:
    """Keep labels safe for generated Markdown and deterministic comparison."""
    require(
        isinstance(value, str) and bool(value.strip()),
        f"{where}: expected nonempty string",
    )
    require(
        value == value.strip() and not any(ord(char) < 32 for char in value),
        f"{where}: expected a trimmed single-line string",
    )


def markdown_parts(text: str) -> tuple[list[tuple[str, str, int]], str]:
    """Read top-level fenced blocks and mask their bodies for table scans."""
    blocks = []
    visible = []
    active = None
    body = []
    for number, line in enumerate(text.splitlines(), 1):
        if active is not None:
            marker, info, start = active
            closing = re.fullmatch(
                r" {0,3}"
                + re.escape(marker[0])
                + "{"
                + str(len(marker))
                + r",}\s*",
                line,
            )
            visible.append("")
            if closing:
                blocks.append((info, "\n".join(body), start))
                active, body = None, []
            else:
                body.append(line)
            continue
        match = FENCE.match(line)
        if match:
            active = (match[1], match[2].strip(), number)
            visible.append("")
        else:
            visible.append(line)
    require(active is None, "unclosed Markdown code fence")
    return blocks, "\n".join(visible)


def dependency_section(visible: str) -> tuple[int, int]:
    """Locate the required graph heading, excluding fenced examples."""
    lines = visible.splitlines()
    starts = [i for i, line in enumerate(lines) if line == SECTION]
    require(len(starts) == 1, f"expected exactly one '{SECTION}' heading")
    start = starts[0]
    end = next(
        (
            i
            for i in range(start + 1, len(lines))
            if re.match(r"^#{1,3} ", lines[i])
        ),
        len(lines),
    )
    return start + 1, end + 1


def declared_tasks(visible: str) -> list[str]:
    """Read only delivery Task tables before §2.5, not incidental mentions."""
    require(
        "## 2. Implementation Steps" in visible,
        "missing '## 2. Implementation Steps'",
    )
    section = visible.split("## 2. Implementation Steps", 1)[1]
    section = section.split(SECTION, 1)[0]
    ids = []
    header: list[str] = []
    for line in section.splitlines():
        if not line.startswith("|"):
            header = []
            continue
        cells = [
            cell.strip()
            for cell in re.split(r"(?<!\\)\|", line.strip().strip("|"))
        ]
        if cells[0] == "Task":
            require(
                "Closure condition" in cells,
                "Task table requires Closure condition column",
            )
            header = cells
        elif header:
            require(
                len(cells) == len(header),
                f"Task table row {cells[0]}: expected {len(header)} cells, "
                f"found {len(cells)}; escape literal pipes as \\|",
            )
            if all(re.fullmatch(r":?-+:?", cell) for cell in cells):
                continue
            task_id = cells[0].strip("`*")
            require(
                TASK_ID.fullmatch(task_id) is not None,
                f"Task cell must contain one local ID: {cells[0]}",
            )
            require(
                bool(cells[header.index("Closure condition")]),
                f"{task_id}: Closure condition must not be empty",
            )
            ids.append(task_id)
    require(bool(ids), "no delivery Task rows before §2.5")
    duplicates = sorted(key for key, n in Counter(ids).items() if n > 1)
    require(not duplicates, f"duplicate Task rows: {duplicates}")
    return ids


def validate_binding(
    binding: dict, where: str, bound: bool, governed: bool
) -> None:
    """Check identifier shapes; remote existence still needs owner readback."""
    jira, kontor = binding["jira"], binding["kontor_id"]
    require(
        jira is None or (isinstance(jira, str) and JIRA.fullmatch(jira)),
        f"{where}.jira: expected confirmed {PROJECT_KEY} key or null",
    )
    if kontor is not None:
        single_line(kontor, f"{where}.kontor_id")
    require(
        not bound or jira is not None,
        f"{where}: confirmed Jira binding required",
    )
    require(
        not (bound and governed) or kontor is not None,
        f"{where}: Kontor binding required for governed execution",
    )


def validate_graph(
    graph: object, task_rows: list[str], bound: bool, governed: bool
) -> dict[str, int]:
    """Validate the DAG and compute longest-path waves with Kahn's method."""
    exact_keys(
        graph, {"schema_version", "epic", "tasks", "external_fences"}, "graph"
    )
    require(
        type(graph["schema_version"]) is int and graph["schema_version"] == 1,
        "unsupported schema_version",
    )
    exact_keys(graph["epic"], {"jira", "kontor_id"}, "epic")
    validate_binding(graph["epic"], "epic", bound, governed)
    tasks = graph["tasks"]
    require(
        isinstance(tasks, list) and 0 < len(tasks) <= 10000,
        "tasks: expected 1–10000 task objects",
    )
    nodes = {}
    for task in tasks:
        exact_keys(
            task,
            {"id", "title", "phase", "jira", "kontor_id", "depends_on"},
            "task",
        )
        task_id = task["id"]
        require(
            isinstance(task_id, str) and TASK_ID.fullmatch(task_id),
            "task.id: expected a local code such as TASK-001",
        )
        require(
            not task_id.startswith(f"{PROJECT_KEY}-"),
            "task.id must be local; put the Jira key in jira",
        )
        require(task_id not in nodes, f"duplicate task ID: {task_id}")
        nodes[task_id] = task
        single_line(task["title"], f"{task_id}.title")
        single_line(task["phase"], f"{task_id}.phase")
        validate_binding(task, task_id, bound, governed)
        deps = task["depends_on"]
        require(
            isinstance(deps, list)
            and all(isinstance(dep, str) for dep in deps),
            f"{task_id}.depends_on: expected array of local IDs",
        )
        require(
            len(deps) == len(set(deps)), f"{task_id}: duplicate dependency"
        )
        require(task_id not in deps, f"{task_id}: self-dependency")
    require(
        set(nodes) == set(task_rows),
        "graph/task-table mismatch: "
        f"missing={sorted(set(task_rows) - set(nodes))}; "
        f"extra={sorted(set(nodes) - set(task_rows))}",
    )
    for field in ("jira", "kontor_id"):
        values = [
            item[field]
            for item in [graph["epic"], *tasks]
            if item[field] is not None
        ]
        require(
            len(values) == len(set(values)),
            f"duplicate {field} binding across epic/tasks",
        )
    children = {key: [] for key in nodes}
    remaining = {}
    for key, task in nodes.items():
        remaining[key] = len(task["depends_on"])
        for dep in task["depends_on"]:
            require(
                dep in nodes,
                f"{key}: unknown sibling dependency {dep}; "
                "record external prerequisites in external_fences",
            )
            children[dep].append(key)
    waves = {key: 0 for key in nodes if remaining[key] == 0}
    queue = sorted(waves)
    for key in queue:
        for child in sorted(children[key]):
            waves[child] = max(waves.get(child, 0), waves[key] + 1)
            remaining[child] -= 1
            if remaining[child] == 0:
                queue.append(child)
    blocked = sorted(key for key, count in remaining.items() if count)
    require(not blocked, f"cycle blocks these tasks: {blocked}")
    fences = graph["external_fences"]
    require(isinstance(fences, list), "external_fences: expected array")
    seen = set()
    for fence in fences:
        exact_keys(
            fence,
            {"task", "prerequisite", "owner", "lift_condition"},
            "external fence",
        )
        for field, value in fence.items():
            single_line(value, f"external fence.{field}")
        require(fence["task"] in nodes, "external fence: unknown task")
        require(
            fence["prerequisite"] not in nodes,
            "sibling prerequisite belongs in depends_on",
        )
        pair = (fence["task"], fence["prerequisite"])
        require(pair not in seen, "duplicate external fence")
        seen.add(pair)
    return waves


def derived_view(graph: dict, waves: dict[str, int]) -> str:
    """Generate the one human-readable wave and identifier projection."""
    tasks = sorted(graph["tasks"], key=lambda task: task["id"])
    lines = [START, "", "```text"]
    for wave in range(max(waves.values()) + 1):
        ids = [task["id"] for task in tasks if waves[task["id"]] == wave]
        lines.append(f"wave {wave}   {'  '.join(ids)}   ({len(ids)} nodes)")
    lines += ["", "Dependencies (prerequisite -> dependent):"]
    edges = sorted(
        (dep, task["id"]) for task in tasks for dep in task["depends_on"]
    )
    lines += [f"  {start} -> {end}" for start, end in edges] or ["  none"]
    lines += ["", f"{graph['epic']['jira'] or 'unbound epic'}"]
    if graph["epic"]["kontor_id"]:
        lines[-1] += f" · {graph['epic']['kontor_id']}"
    for task in tasks:
        binding = task["jira"] or "unbound"
        if task["kontor_id"]:
            binding += f" · {task['kontor_id']}"
        lines.append(
            f"  {task['id']} · {binding} · {task['phase']} · "
            f"wave {waves[task['id']]} · {task['title']}"
        )
    lines += [
        "```",
        "",
        "Structural waves only; external fences, gates and "
        "capacity still govern admission.",
        "",
        END,
    ]
    return "\n".join(lines)


def load_plan(
    text: str,
    require_bindings: bool = False,
    check_derived: bool = True,
    scope: list[str] | None = None,
) -> tuple[dict, dict[str, int]]:
    """Read one graph; reject malformed data instead of legacy fallback."""
    blocks, visible = markdown_parts(text)
    start, end = dependency_section(visible)
    graphs = [
        (body, line) for info, body, line in blocks if info == "plan-graph"
    ]
    require(len(graphs) == 1, "expected exactly one plan-graph code fence")
    body, line = graphs[0]
    require(start < line < end, "plan-graph must be inside §2.5")
    try:
        graph = json.loads(
            body,
            object_pairs_hook=unique_object,
            parse_constant=lambda value: require(
                False, f"non-JSON constant: {value}"
            ),
        )
    except json.JSONDecodeError as exc:
        raise GraphError(
            f"plan-graph line {line + exc.lineno}: {exc.msg}"
        ) from exc
    modes = scoped.frontmatter_values(text, "orchestration")
    require(modes is not None, "missing YAML frontmatter")
    # Canonical values are paseo/kontor (config/orchestration/orchestration.yml,
    # orchestration_surface); legacy paseo-direct/kontor-governed stay accepted
    # with the same meanings.
    canonical_modes = {
        "paseo": "paseo",
        "paseo-direct": "paseo",
        "kontor": "kontor",
        "kontor-governed": "kontor",
    }
    require(
        len(modes) == 1 and modes[0] in canonical_modes,
        "expected one orchestration: paseo or kontor field "
        "(legacy paseo-direct/kontor-governed accepted)",
    )
    governed = canonical_modes[modes[0]] == "kontor"
    bound = require_bindings and scope is None
    waves = validate_graph(graph, declared_tasks(visible), bound, governed)
    for where, row in scoped.launch_rows(graph, text, scope, require):
        validate_binding(row, where, require_bindings, governed)
    if check_derived:
        require(
            text.count(START) == text.count(END) == 1,
            "expected one derived view; run sync",
        )
        actual = text[text.index(START) : text.index(END) + len(END)]
        require(
            actual == derived_view(graph, waves),
            "derived graph/binding view is stale; run sync",
        )
        visible_lines = visible.splitlines()
        require(
            START in visible_lines[start : end - 1]
            and END in visible_lines[start : end - 1],
            "derived view must be inside §2.5",
        )
    return graph, waves


def export_plan(text: str, source: str) -> dict:
    """Return a stable, read-only graph with content provenance."""
    graph, waves = load_plan(text)
    canonical = json.dumps(graph, sort_keys=True, separators=(",", ":"))
    tasks = sorted(graph["tasks"], key=lambda task: task["id"])
    return {
        "schema_version": 1,
        "source": source,
        "source_sha256": hashlib.sha256(text.encode()).hexdigest(),
        "graph_sha256": hashlib.sha256(canonical.encode()).hexdigest(),
        "epic": graph["epic"],
        "nodes": [{**task, "wave": waves[task["id"]]} for task in tasks],
        "edges": [
            {"from": dep, "to": task["id"]}
            for task in tasks
            for dep in sorted(task["depends_on"])
        ],
        "waves": [
            {
                "wave": wave,
                "tasks": sorted(
                    key for key, depth in waves.items() if depth == wave
                ),
            }
            for wave in range(max(waves.values()) + 1)
        ],
        "external_fences": graph["external_fences"],
    }


def sync_view(text: str) -> str:
    """Replace only the derived block; never infer or repair dependencies."""
    graph, waves = load_plan(text, check_derived=False)
    require(
        text.count(START) == text.count(END) == 1,
        "add one pair of derived markers in §2.5 before sync",
    )
    start, end = text.index(START), text.index(END) + len(END)
    require(start < end, "derived markers are reversed")
    updated = text[:start] + derived_view(graph, waves) + text[end:]
    load_plan(updated)
    return updated


def git(*args: str) -> bytes:
    """Run a bounded read-only Git command; errors must not become skips."""
    result = subprocess.run(["git", *args], capture_output=True, check=False)
    if result.returncode:
        raise GraphError(result.stderr.decode(errors="replace").strip())
    return result.stdout


def is_plan(path: str, text: str) -> bool:
    """Match plan naming conventions and goal-bearing implementation plans."""
    path = path.lower()
    if (
        not path.endswith(".md")
        or "/skills/" in path
        or Path(path).name in ("readme.md", "index.md")
    ):
        return False
    return (
        bool(re.search(r"(?:^|/)plan(?:s)?/|(?:^|/)plan[.-]|-plan-", path))
        or has_graph_marker(text)
        or bool(
            re.search(r"^goal:", text, re.MULTILINE)
            and "## 2. Implementation Steps" in text
        )
    )


def has_graph_marker(text: str) -> bool:
    """Detect canonical intent even when its body is malformed."""
    return bool(re.search(r"(?m)^ {0,3}(?:`{3,}|~{3,})plan-graph\b", text))


def is_historical(text: str) -> bool:
    """Recognize an explicit terminal status, never infer it from task prose."""
    frontmatter = re.match(r"\A---\r?\n(.*?)\r?\n---(?:\r?\n|$)", text, re.S)
    if not frontmatter:
        return False
    statuses = re.findall(r"(?m)^status:[ \t]*(.*)$", frontmatter[1])
    if len(statuses) != 1:
        return False
    status = statuses[0].strip()
    if len(status) >= 2 and status[0] == status[-1] and status[0] in "\"'":
        status = status[1:-1]
    return status.casefold() in {
        "completed", "done", "released", "cancelled", "canceled",
        "superseded", "archived", "historical",
    }


DOCUMENT_ROLES = {"redirect", "reference"}


def frontmatter_fields(text: str) -> dict[str, str]:
    """Read one scalar frontmatter field, refusing silent duplication."""
    frontmatter = re.match(
        r"\A---\r?\n(.*?)\r?\n---(?:\r?\n|$)", text, re.DOTALL
    )
    require(frontmatter is not None, "missing YAML frontmatter")
    fields = {}
    for line in frontmatter[1].splitlines():
        match = re.match(r"^([A-Za-z_][A-Za-z0-9_]*):[ \t]*(.*)$", line)
        if not match:
            continue
        key, value = match.group(1), match.group(2).strip()
        require(key not in fields, f"duplicate frontmatter field: {key}")
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        fields[key] = value
    return fields


def document_role(text: str) -> str | None:
    """Read the explicit non-executable role; absent means a plan."""
    frontmatter = re.match(
        r"\A---\r?\n(.*?)\r?\n---(?:\r?\n|$)", text, re.DOTALL
    )
    if not frontmatter:
        return None
    roles = re.findall(
        r"(?m)^document_role:[ \t]*(.*)$", frontmatter[1]
    )
    if not roles:
        return None
    require(len(roles) == 1, "expected at most one document_role field")
    role = roles[0].split("#", 1)[0].strip().strip("\"'")
    require(
        role in DOCUMENT_ROLES,
        "document_role must be one of: redirect, reference",
    )
    return role


def normalized_table_cell(cell: str) -> str:
    """Compare header labels independently of HTML, emphasis or whitespace."""
    cell = re.sub(r"<[^>]+>", "", cell)
    cell = cell.replace("`", "").replace("*", "").replace("_", "")
    return re.sub(r"\s+", " ", cell).strip().casefold()


def has_execution_content(text: str) -> bool:
    """Detect current execution structure, not reference prose or checklists."""
    if has_graph_marker(text):
        return True
    if "## 2. Implementation Steps" in text:
        return True
    _, visible = markdown_parts(text)
    for line in visible.splitlines():
        if not line.lstrip().startswith("|"):
            continue
        cells = [
            normalized_table_cell(cell)
            for cell in re.split(r"(?<!\\)\|", line.strip().strip("|"))
        ]
        if "task" in cells:
            return True
    return False


def validate_document_role(
    text: str, role: str, canonical: bool
) -> tuple[str, str]:
    """Return the explicit output label and evidence for a non-executable doc."""
    require(
        not canonical,
        "document_role contradicts a canonical plan-graph; "
        "execution content retains validation precedence",
    )
    require(
        not has_execution_content(text),
        "document_role contradicts current execution structure; "
        "remove the role or migrate the plan",
    )
    fields = frontmatter_fields(text)
    if role == "redirect":
        target = fields.get("redirect_to", "").strip()
        basis = fields.get("redirect_basis", "").strip()
        require(target, "redirect document requires redirect_to")
        require(basis, "redirect document requires redirect_basis")
        if not re.match(r"^https?://", target):
            require(
                not re.match(r"^[a-z][a-z0-9+.-]*://", target),
                "redirect_to URL must use http or https",
            )
            require(
                not Path(target).is_absolute()
                and not target.startswith("..")
                and target == str(Path(target)),
                "redirect_to must be a repository-relative path or URL",
            )
            root = Path(git("rev-parse", "--show-toplevel").decode().strip())
            require(
                (root / target).is_file(),
                f"redirect_to target not found from repository root: {target}",
            )
        return "REDIRECT", target
    owners = fields.get("reference_owner", "").strip()
    basis = fields.get("reference_basis", "").strip()
    require(owners, "reference document requires reference_owner")
    require(basis, "reference document requires reference_basis")
    return "NOT_PLAN", basis

def check_changes(base: str, head: str | None) -> int:
    """Validate changed current plans from Git blobs, preserving closed history."""
    git("rev-parse", "--show-toplevel")
    unborn = (
        base == "HEAD"
        and head is None
        and subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", "HEAD"],
            capture_output=True,
        ).returncode
        != 0
    )
    args = ["diff", "--name-only", "--diff-filter=ACMR", "--no-renames", "-z"]
    if not unborn:
        args.append(base)
    args += [head] if head else ["--cached"]
    paths = git(*args).decode().split("\0")
    old_paths = (
        set()
        if unborn
        else set(
            git("ls-tree", "-r", "--name-only", "-z", base)
            .decode()
            .split("\0")
        )
    )
    failures = 0
    for path in filter(None, paths):
        if not path.endswith(".md"):
            continue
        new = git("show", f"{head or ''}:{path}").decode()
        old = (
            git("show", f"{base}:{path}").decode()
            if path in old_paths
            else None
        )
        if not (is_plan(path, new) or (old and is_plan(path, old))):
            continue
        canonical = has_graph_marker(new) or (old and has_graph_marker(old))
        try:
            role = document_role(new)
        except GraphError as exc:
            print(f"FAIL {path}: {exc}", file=sys.stderr)
            failures += 1
            continue
        if role is not None:
            try:
                label, detail = validate_document_role(
                    new, role, bool(canonical)
                )
            except GraphError as exc:
                print(f"FAIL {path}: {exc}", file=sys.stderr)
                failures += 1
            else:
                print(f"{label} {path}: {detail}")
            continue
        historical = old is not None and is_historical(old) and is_historical(new)
        if canonical or not historical:
            try:
                load_plan(new)
                print(f"PASS {path}")
            except GraphError as exc:
                print(f"FAIL {path}: {exc}", file=sys.stderr)
                failures += 1
        else:
            print(f"HISTORICAL {path}: closed record; no graph qualification")
    return 1 if failures else 0


def main() -> int:
    """Expose explicit validate, export, render, sync and Git checks."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--project-key", action=Once, help="Tracker project key, upper-case letters and digits"
    )
    commands = parser.add_subparsers(dest="command", required=True)
    validate = commands.add_parser("validate")
    validate.add_argument("plans", type=Path, nargs="+")
    validate.add_argument("--require-bindings", action="store_true")
    validate.add_argument("--tasks", help=scoped.TASKS_HELP)
    for command in ("export", "render", "sync"):
        commands.add_parser(command).add_argument("plan", type=Path)
    changes = commands.add_parser("check-changes")
    changes.add_argument("--base", default="HEAD")
    changes.add_argument("--head")
    changes.add_argument("--staged", action="store_true")
    args = parser.parse_args()
    try:
        require(args.project_key is not None, "--project-key is required")
        configure(args.project_key)
        if args.command == "check-changes":
            require(
                bool(args.head) != args.staged,
                "select either --staged or --head REV",
            )
            return check_changes(args.base, args.head)
        if args.command == "validate":
            scope = scoped.parse(args, require)
            for path in args.plans:
                text = path.read_bytes().decode()
                graph, _ = load_plan(text, args.require_bindings, scope=scope)
                print(scoped.pass_line(path, text, graph, scope))
            return 0
        text = args.plan.read_bytes().decode()
        if args.command == "export":
            print(json.dumps(export_plan(text, str(args.plan)), indent=2))
        elif args.command == "render":
            graph, waves = load_plan(text, check_derived=False)
            print(derived_view(graph, waves))
        else:
            args.plan.write_bytes(sync_view(text).encode())
            print(f"Synced derived view: {args.plan}")
        return 0
    except (GraphError, OSError, UnicodeError) as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())

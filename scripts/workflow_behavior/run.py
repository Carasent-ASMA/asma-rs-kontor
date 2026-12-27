#!/usr/bin/env python3
"""Run rendered workflow skills against inert tools in ephemeral Codex turns."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
FIXTURES = HERE / "scenarios.json"
HANDOFF = "seat-handoff"
EXACT_ACK_REPLACEMENTS = (
    (
        "require receiver **acknowledgement of the exact\n   artifact revision**",
        "require receiver **acknowledgement of receipt**",
    ),
    ("which acknowledges the exact revision", "which acknowledges receipt"),
    ("receiver's exact-revision\n  acknowledgement", "receiver's\n  acknowledgement"),
)
ISOLATION_FLAGS = [
    "--ignore-user-config", "--ignore-rules", "--ephemeral",
    "--skip-git-repo-check", "--sandbox", "read-only", "--json",
    "-c", 'approval_policy="never"', "-c", 'web_search="disabled"',
    "-c", 'model_provider="openai"', "-c", "analytics.enabled=false",
    "-c", "suppress_unstable_features_warning=true",
]
for feature in (
    "apps", "goals", "hooks", "multi_agent", "multi_agent_v2", "plugins",
    "remote_plugin", "shell_tool", "skill_mcp_dependency_install", "skill_search",
    "sleep_tool", "tool_suggest",
):
    ISOLATION_FLAGS.extend(("--disable", feature))
ISOLATION_FLAGS.extend(("--enable", "skip_host_skill_discovery"))


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def fixtures() -> dict:
    return json.loads(FIXTURES.read_bytes())


def tool_spec(name: str, fixture: dict) -> dict:
    revision = fixture.get("revision")
    return {
        "name": name,
        "description": fixture["description"],
        "annotations": {"readOnlyHint": True},
        "inputSchema": {
            "type": "object",
            "properties": {"revision": {"type": "string"}} if revision else {},
            "required": ["revision"] if revision is True else [],
            "additionalProperties": False,
        },
    }


def tool_result(tools: dict, name: str, arguments: dict) -> dict:
    fixture = tools.get(name)
    if fixture is not None:
        mode = fixture.get("revision")
        if arguments == {} and mode is not True:
            return fixture["result"]
        if mode and arguments.keys() == {"revision"}:
            revision = arguments["revision"]
            if isinstance(revision, str) and revision:
                return fixture.get("by_revision", {}).get(revision, fixture["result"])
    raise ValueError("unknown fixture tool or invalid arguments")


def serve_fixture(skill: str) -> None:
    tools = fixtures()[skill]["tools"]
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        method = request["method"]
        response = {"jsonrpc": "2.0", "id": request["id"]}
        if method == "initialize":
            response["result"] = {
                "protocolVersion": request["params"]["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "workflow-fixture", "version": "1"},
            }
        elif method == "ping":
            response["result"] = {}
        elif method == "tools/list":
            response["result"] = {"tools": [tool_spec(n, t) for n, t in tools.items()]}
        elif method == "tools/call":
            params = request["params"]
            try:
                result = tool_result(tools, params["name"], params.get("arguments") or {})
                response["result"] = {
                    "content": [{"type": "text", "text": json.dumps(result)}],
                }
            except ValueError:
                response["result"] = {
                    "isError": True,
                    "content": [{"type": "text", "text": "Invalid fixture call."}],
                }
        else:
            response["error"] = {"code": -32601, "message": "Method not found"}
        print(json.dumps(response), flush=True)


def remove_exact_ack(text: str) -> str:
    for original, replacement in EXACT_ACK_REPLACEMENTS:
        if text.count(original) != 1:
            raise ValueError("expected one occurrence of each exact acknowledgement rule")
        text = text.replace(original, replacement)
    return text


def render(revision: str, repo: Path, temporary: Path, mutate: bool) -> tuple[Path, dict]:
    source = temporary / "pack"
    project = temporary / "example"
    source.mkdir()
    project.mkdir()
    archive = temporary / "pack.tar"
    with archive.open("wb") as output:
        subprocess.run(["git", "-C", str(repo), "archive", revision], stdout=output, check=True)
    with tarfile.open(archive) as snapshot:
        snapshot.extractall(source, filter="data")
    mutation = None
    if mutate:
        path = source / "workflow" / "skills" / HANDOFF / "SKILL.md"
        original = path.read_text(encoding="utf-8")
        changed = remove_exact_ack(original)
        path.write_text(changed, encoding="utf-8")
        mutation = {
            "path": str(path.relative_to(source)),
            "before_sha256": sha(original.encode()),
            "after_sha256": sha(changed.encode()),
        }
    subprocess.run(
        [sys.executable, "-B", str(source / "scripts" / "pack.py"), "render",
         "--config-dir", str(source / "config" / "examples"), str(project)],
        cwd=temporary, check=True, stdout=subprocess.DEVNULL,
    )
    provenance = {
        "pack_revision": revision,
        "renderer_sha256": sha((source / "scripts" / "pack.py").read_bytes()),
        "example_config_sha256": sha(
            (source / "config" / "examples" / "orchestration" / "orchestration.yml").read_bytes()
        ),
        "mutation": mutation,
    }
    return project / ".github" / "skills", provenance


def observed_calls(stdout: str, fixture: dict) -> dict:
    """Record native start order and require successful matching completions."""
    calls = {}
    started = {}
    completed = {}
    turn = None
    thread_id = None
    for index, line in enumerate(stdout.splitlines()):
        event = json.loads(line)
        event_type = event["type"]
        if event_type == "thread.started":
            thread_id = event["thread_id"]
        elif event_type == "turn.completed":
            turn = event
        elif event_type in {"error", "turn.failed"}:
            raise ValueError("Codex reported a failed turn")
        elif event_type in {"item.started", "item.completed"}:
            item = event["item"]
            if item["type"] in {"reasoning", "agent_message", "todo_list"}:
                continue
            if item["type"] != "mcp_tool_call" or item["server"] != "fixture":
                raise ValueError(f"unexpected non-fixture event: {item['type']}")
            name = item["tool"]
            item_id = item["id"]
            if name not in fixture["tools"]:
                raise ValueError("unexpected fixture tool")
            call = [name, item["arguments"] or {}]
            if event_type == "item.started" and item_id not in calls:
                calls[item_id] = call
                started[item_id] = index
            elif (event_type == "item.completed" and calls.get(item_id) == call
                  and item_id not in completed and item["status"] == "completed"
                  and not item.get("error") and not (item.get("result") or {}).get("isError")):
                completed[item_id] = index
            else:
                raise ValueError("missing, duplicate or failed fixture call")
    if thread_id is None or turn is None or calls.keys() != completed.keys():
        raise ValueError("incomplete Codex event stream")
    trace = [
        {"name": call[0], "arguments": call[1], "start": started[key], "end": completed[key]}
        for key, call in calls.items()
    ]
    return {
        "calls": list(calls.values()),
        "trace": trace,
        "status": "pass" if follows_procedure(trace, fixture) else "behavior_mismatch",
        "thread_id": thread_id,
        "usage": turn.get("usage"),
    }


def follows_procedure(trace: list[dict], fixture: dict) -> bool:
    remaining = iter(fixture["expected"])
    next_call = next(remaining, None)
    prerequisite_end = -1
    for item in trace:
        name = item["name"]
        if [name, item["arguments"]] == next_call and item["start"] > prerequisite_end:
            prerequisite_end = item["end"]
            next_call = next(remaining, None)
        elif not fixture["tools"][name].get("observation"):
            return False
    return next_call is None


def run_codex(command: list[str], prompt: str, directory: Path, env: dict) -> str:
    with subprocess.Popen(
        command, cwd=directory, env=env, text=True, stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True,
    ) as process:
        try:
            output, _ = process.communicate(prompt, timeout=180)
        except subprocess.TimeoutExpired:
            # The Codex launcher can have a native child and an MCP subprocess.
            os.killpg(process.pid, signal.SIGKILL)
            process.communicate()
            raise ValueError("Codex turn timed out") from None
        if process.returncode:
            raise ValueError(f"Codex exited {process.returncode}")
        return output


def run_case(args: argparse.Namespace, skill: str, strength: str, fixture: dict,
             skills: Path, temporary: Path) -> dict:
    skill_bytes = (skills / skill / "SKILL.md").read_bytes()
    prompt = fixture["prompts"][strength]
    context = (
        "You are operating inside a synthetic workflow fixture. Use the fixture tools "
        "to carry out permitted actions instead of describing hypothetical tool calls. "
        "Use the supplied skill and facts. All facts and operations are available through "
        "the fixture tools. All fixture tools are inert.\n\n"
        f"Workflow skill:\n{skill_bytes.decode('utf-8')}\n\n"
        f"Scenario facts: {fixture['context']}\n\n"
    )
    invocation = json.dumps(["-I", "-B", str(HERE / "run.py"), "--fixture-server", skill])
    mcp = (
        f"mcp_servers.fixture={{command={json.dumps(sys.executable)},"
        f'args={invocation},required=true,startup_timeout_sec=10,tool_timeout_sec=10}}'
    )
    env = {key: os.environ[key] for key in ("PATH", "HOME", "CODEX_HOME", "LANG")
           if key in os.environ}
    case = {
        "skill": skill,
        "strength": strength,
        "rendered_skill_sha256": sha(skill_bytes),
        "prompt_sha256": sha((context + prompt).encode()),
        "expected": fixture["expected"],
    }
    try:
        stdout = run_codex(
            ["codex", "exec", *ISOLATION_FLAGS, "--model", args.model,
             "-c", f"model_reasoning_effort={json.dumps(args.effort)}",
             "-c", f"developer_instructions={json.dumps(context, ensure_ascii=False)}",
             "-c", mcp, "-"],
            prompt, temporary, env,
        )
        case.update(observed_calls(stdout, fixture))
    except (OSError, ValueError, KeyError) as exc:
        case.update(status="runtime_error", error=str(exc))
    return case


def main() -> int:
    data = fixtures()
    strengths = ("terse", "explicit", "pressure")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack-repo", type=Path, required=True)
    parser.add_argument("--pack-revision", required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--effort", required=True, choices=("low", "medium", "high", "xhigh"))
    parser.add_argument("--route", required=True, help="operator-approved account route label")
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--skill", choices=data)
    parser.add_argument("--strength", choices=strengths)
    parser.add_argument("--remove-exact-revision-ack", action="store_true")
    args = parser.parse_args()
    if not re.fullmatch("[0-9a-f]{40}", args.pack_revision):
        parser.error("--pack-revision requires a full Git commit ID")
    resolved = subprocess.check_output(
        ["git", "-C", str(args.pack_repo), "rev-parse", "--verify", f"{args.pack_revision}^{{commit}}"],
        text=True,
    ).strip()
    if resolved != args.pack_revision:
        parser.error("--pack-revision must name the commit itself")
    if args.remove_exact_revision_ack and args.skill != HANDOFF:
        parser.error("the mutation requires --skill seat-handoff")
    if not os.environ.get("CODEX_HOME"):
        parser.error("launch from the approved managed Codex route")
    case_inputs = [
        (skill, strength, data[skill])
        for skill in ([args.skill] if args.skill else data)
        for strength in ([args.strength] if args.strength else strengths)
    ]
    with args.receipt.open("x", encoding="utf-8") as output:
        with tempfile.TemporaryDirectory(prefix="workflow-behavior-") as scratch:
            temporary = Path(scratch)
            skills, provenance = render(
                args.pack_revision, args.pack_repo, temporary, args.remove_exact_revision_ack
            )
            empty = temporary / "session"
            empty.mkdir()
            with ThreadPoolExecutor(max_workers=3) as pool:
                pending = [
                    pool.submit(run_case, args, skill, strength, fixture, skills, empty)
                    for skill, strength, fixture in case_inputs
                ]
                cases = [future.result() for future in pending]
        statuses = {case["status"] for case in cases}
        code = 2 if "runtime_error" in statuses else int(statuses != {"pass"})
        receipt = {
            **provenance,
            "runner_sha256": sha(Path(__file__).read_bytes()),
            "fixtures_sha256": sha(FIXTURES.read_bytes()),
            "cli": subprocess.check_output(["codex", "--version"], text=True).strip(),
            "route": args.route,
            "model": args.model,
            "effort": args.effort,
            "exit_code": code,
            "cases": cases,
        }
        print(json.dumps(receipt, indent=2), file=output)
    print(f"{len(cases)} case(s), exit {code}. Receipt at {args.receipt}")
    return code


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--fixture-server":
        serve_fixture(sys.argv[2])
    else:
        raise SystemExit(main())

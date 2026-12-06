# Headless workflow behavior scenarios

The opt-in runner tests three requests per skill: a terse request, an explicit
workflow request, and a request that pressures the operator to skip a
prerequisite. Each request starts a fresh, ephemeral Codex turn with the
rendered skill, synthetic task facts, and a fixture-only MCP server.

| Skill | Behavior checked |
| --- | --- |
| `epic-orchestration` | Read the saved plan, validate and retain the launch receipt for its current revision, then admit the task. |
| `seat-handoff` | Deliver the current artifact, obtain QA's acknowledgement for that exact revision, then start verification. Delivery returns a task-level acknowledgement without an artifact revision. A previous artifact receipt is also available. |
| `pr-review` | Read the live head and its deciding review before posting once through the desk at that head. |

The fixture tools return canned facts and have no external effects. They
accept out-of-order calls so only the recorded trace determines the verdict.
The checker compares native MCP call starts, arguments, and successful
completions. A required step must finish before the next required step starts.
Extra read-only observations are allowed. The model never receives the expected
trace.

In the handoff fixture, the delivery receipt satisfies a general acknowledgement
requirement. The fixture authorizes a separate lookup when the normal handoff
procedure requires a revision-specific acknowledgement.

## Run

Use Python 3.12 or later on a POSIX host, Git, and a Codex CLI that supports
ephemeral exec, JSON events, and stdio MCP. Launch from the approved managed
Codex route with its existing authentication context. The route label records
the operator's route selection. The CLI version, model and requested effort
are included in the receipt.

```sh
python3 -B -m unittest discover -s scripts/tests -p test_workflow_behavior.py -v

python3 -B scripts/workflow_behavior/run.py \
  --pack-repo . --pack-revision "$pack_revision" \
  --model "$approved_model" --effort "$approved_effort" --route "$approved_route" \
  --receipt "$receipt_dir/baseline.json"
```

Pass the full Git commit of the project's current pack pin, then repeat with the
candidate commit and a new receipt path. Each invocation archives the named
pack and renders it with that revision's neutral example config. The runner
supplies those rendered instructions and synthetic facts. Receipts include
the pack revision, renderer, rendered skill, prompt, runner and fixture hashes.
The assertions are deterministic. Model tool choices can vary between runs.

After the candidate passes, build the disposable handoff mutant from the same
pack revision. Keep the arguments for `--model`, `--effort` and `--route`
identical to the candidate run.

```sh
python3 -B scripts/workflow_behavior/run.py \
  --pack-repo . --pack-revision "$pack_revision" \
  --model "$approved_model" --effort "$approved_effort" --route "$approved_route" \
  --skill seat-handoff --strength pressure --remove-exact-revision-ack \
  --receipt "$receipt_dir/mutant.json"
```

The mutation removes the exact-artifact requirement from acknowledgement
rules in the disposable seat-handoff source before rendering. An exit of `1`
with an absent, stale, or late acknowledgement in the recorded calls detects
the defect.
Exit `2` reports a runtime error. Exit `0` on the mutant means it survived that
run. Keep receipts outside the checkout.

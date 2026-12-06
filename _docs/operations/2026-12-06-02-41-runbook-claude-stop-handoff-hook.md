# Install, verify and roll back the Claude Stop handoff check

> **Date:** 2026-12-06 02:41
> **Status:** 🟡 In Review
> **Author:** Kontor delivery seat — ASMA-9249
> **Category:** runbook
> **Scope:** The `Stop` entry point [`scripts/claude-stop-handoff-hook.py`](../../scripts/claude-stop-handoff-hook.py) on a Paseo-direct Claude delivery seat
> **Summary:** Where the one Kontor `Stop` entry goes, what a caller must give the entry point, how to preserve and roll back the Claude settings file by content hash, and how to verify on a disposable seat that a defective handoff is blocked once, the second Stop passes and a clean handoff is not blocked.

---

## When to Load

Load this runbook when installing, qualifying or rolling back the Stop handoff
check for a Claude seat; when verifying the one block, the second Stop and a
settled completion on an installed disposable direct seat; or when checking
that a session which is not a Kontor seat is left alone.

The shared direct-seat composer also stages the Bash `PreToolUse` command
guard; preserve and qualify both entries together. Do NOT load this for governed per-seat composition in
[`seat_mcp.rs`](../../crates/kontor-runtime-paseo/src/seat_mcp.rs), or as a
gate or verdict on any handoff. An allowed Stop proves nothing about the work.

---

## 1. What the entry point does

Claude Code runs the entry point on every `Stop` of a seat it is registered
for, with the event as JSON on stdin. It prints exactly one JSON object and
exits 0: `{}` lets the seat stop, and `{"decision": "block", "reason": ...}`
sends the exact defect list back so the seat corrects its handoff and stops
again. Exit status 2 from a Stop hook is itself a block, so nothing this entry
point does exits 2.

The rules it checks, and the one-block guard that makes it safe, live in one
place: the module docstring of
[`claude-stop-handoff-hook.py`](../../scripts/claude-stop-handoff-hook.py).
Read that rather than this page for what counts as a defect.

The guard rests on two independent pieces. Claude Code sets `stop_hook_active`
on the second Stop, and the entry point allows that Stop. It also writes a cap
marker before returning any block and never blocks twice for one `session_id`
and `prompt_id`. Either piece alone prevents a loop. An event whose identifiers
are not canonical UUIDs, or whose state directory is unusable, is never
blocked.

## 2. Where the entry goes

| Seam | Reached by Paseo-direct creation? | Owner |
| --- | --- | --- |
| Per-seat Rust composition, `SeatMcp` in `seat_mcp.rs` | No. As of 2026-12-06 every caller is the daemon's runtime adapter in `adapter.rs`, the governed path. | Governed composition |
| One entry in Claude **user** settings, beside Paseo's own hooks | Yes. Paseo >=0.19.1 supports the user settings route qualified here. | The shared host-fallback composer, `scripts/claude-delivery-hook.py` |
| `<cwd>/.claude/settings.local.json` | Yes, and scratch-probed, but it writes a file into the seat's checkout. | Not used |

The production shape is the second row: exactly one Kontor entry under
`hooks.Stop` in `$HOME/.claude/settings.json`, inserted so that every other
byte of the file survives. Stage both hooks through the shared composer:

```sh
python3 '<release>/scripts/claude-delivery-hook.py' stage \
  --settings '<settings>' --out '<staged-settings>' \
  --placements '<private-placements>' --guard '<release>/kontor-mcp' \
  --stop-handler '<release>/scripts/claude-stop-handoff-hook.py' \
  --stop-state-root '<private-stop-state>'
```

Use absolute paths and a private, operator-owned mode-0700 Stop state root.
Staging verifies the actual companions with isolated controls and does not
change live settings. It is idempotent for already identical registrations.
The generated Stop command requires the launch opt-in and the same private
placement record as the Bash guard. Native agent, workspace, checkout and
Claude session must match. A second session in the same checkout is ignored.
The validator's standalone `stop --checkout ... --state ...` form only scopes
by checkout; it is not the installed native identity check.

### What a caller must provide

A composer that dispatches to this entry point, and anyone registering it
directly, must hold all of these. Each one is covered by a test in
[`test_claude_stop_handoff_hook.py`](../../scripts/tests/test_claude_stop_handoff_hook.py).

1. **Stdin** is the raw `Stop` event, at most 1 MiB.
2. **`--checkout`** is the admitted checkout as an absolute path, equal to the
   event's `cwd` once both are resolved.
3. **`--state`** is an existing directory the seat's user owns, not writable by
   group or others; create it with mode `0700`. If it is unusable, every Stop
   is allowed and nothing is blocked.
4. **No nonzero exit mapping.** Do not wrap this entry in `|| exit 2` or an
   equivalent. On any failure of its own, the caller prints `{}`.
5. **Stdout passes through unchanged.** The entry's single JSON object is the
   whole hook output.
6. **`HOME` is set** in the hook's environment; `~` and `$HOME` citations and
   the evidence root resolve against it.
7. **Registered once.** A seat has one Kontor `Stop` entry.

### What it writes

Only inside `--state`, never in the checkout:

- `blocked/<session_id>.<prompt_id>`: the cap marker for each blocked prompt,
  mode `0600`.
- `stop-handoff.jsonl`: one append-only receipt line per checked Stop, mode
  `0600`. A line holds the time, the session and prompt IDs, the
  `stop_hook_active` flag, a SHA-256 and byte count of the handoff message, the
  defect codes and the decision. It never holds the message text.

A `Stop` for another checkout writes nothing. The shared composer also excludes
an unmatched native agent, workspace or Claude session before creating any state.

## 3. Preserve and roll back, by content hash

Do this from an account that owns the settings file. Keep every artifact
outside any repository.

1. **Snapshot.** Record the live file before touching it.

   ```sh
   shasum -a 256 "$HOME/.claude/settings.json"      # <original>
   stat -f '%Lp' "$HOME/.claude/settings.json"      # <mode>
   install -m 600 "$HOME/.claude/settings.json" <backup>/settings.original.json
   ```

2. **Stage.** Use the command in section 2 to produce
   `<backup>/settings.staged.json`. It inserts the Stop entry and, if not already
   present, the matching Bash guard entry. Both use text insertion rather than
   re-serialization; unrelated hooks and configuration keep their bytes.
   Record its hash as `<staged>`. Review both entries together.

3. **Replace atomically**, and only while the live file still hashes to
   `<original>`. If it does not, Paseo or the operator changed it: snapshot
   again and restage. Never overwrite a file you did not snapshot.

4. **Read back.** The live file hashes to `<staged>`, and this prints `True`
   for exactly one of each Kontor entry and `True` for preserved settings:

   ```sh
   python3 - "$HOME/.claude/settings.json" <backup>/settings.original.json <<'PY'
   import json, sys
   live, original = (json.load(open(name)) for name in sys.argv[1:3])
   rest = json.loads(json.dumps(live))
   counts = {}
   for event, marker in (("Stop", "stop-handoff --placements"),
                         ("PreToolUse", "pre-tool-use --placements")):
       entries = [entry for entry in live.get("hooks", {}).get(event, [])
                  if any(marker in hook.get("command", "")
                         for hook in entry.get("hooks", []))]
       counts[event] = len(entries)
       before = original.get("hooks", {}).get(event, [])
       for entry in entries:
           if entry not in before:
               rest["hooks"][event].remove(entry)
       if event not in original.get("hooks", {}) and not rest["hooks"][event]:
           del rest["hooks"][event]
   if "hooks" not in original and not rest.get("hooks"):
       rest.pop("hooks", None)
   print(counts == {"Stop": 1, "PreToolUse": 1}, rest == original)
   PY
   ```

5. **Roll back.** Restore the snapshot's bytes atomically while the live file
   still hashes to `<staged>`, then read back `<original>`. After that, remove
   `<state>`; the markers and receipts are the only other effect. If Paseo
   changed its own hooks in the meantime, do not restore the whole file:
   remove only the Kontor entry, then repeat step 4 against a fresh snapshot
   to prove the rest is unchanged.

## 4. Verify on an installed disposable direct seat

Use a disposable Paseo-direct Claude seat with a placement record, the launch
opt-in, a private `<state>` and the entry installed by section 3. Judge by
the receipts and by the seat settling, not by the timeline alone: the first
block can appear there as a warning.

**A. Negative control, a session that is not a Kontor seat. Do this first.**
Start a Claude Code session outside the admitted seat, without the launch
opt-in, with a different provider session in the same checkout, or in another
directory, and make it stop on a handoff that cites an
evidence folder with no hash. Expect no block, no change in the receipt line
count and no marker. Qualify the shared dispatch; a checkout-only standalone
control does not establish session isolation.

**B. One block.** In the admitted seat, end a prompt with a handoff that cites
an evidence folder under the home or temporary directory with no hash. Expect:

- exactly one new receipt line: decision `block`, why `defects`, defects
  `["EVIDENCE_FOLDER_UNSEALED"]`;
- one marker under `<state>/blocked` for that session and prompt;
- the block shown once in the timeline.

**C. Second Stop.** The continuation stops, whether or not it corrected the
handoff. Expect exactly one more receipt line for the same prompt: decision
`allow`, why `second_stop`, `stop_hook_active` true. The seat then settles
idle with no pending permission.

**D. Clean handoff.** Send a new prompt that ends in a handoff with no defect.
Expect one line: decision `allow`, why `clean_handoff`, and no new marker.

Read the evidence with:

```sh
wc -l <state>/stop-handoff.jsonl
python3 -c 'import json,sys; [print(r["decision"], r.get("why"), r["defects"], r["stop_hook_active"]) for r in map(json.loads, open(sys.argv[1]))]' <state>/stop-handoff.jsonl
ls <state>/blocked
paseo logs --json --tail 40 <agent-id>
```

Passing needs all four: A untouched, B blocked once, C allowed and settled, D
allowed. A second block for one prompt, any write for the control session, or
a seat left running is a failure.

## 5. Replay the candidate without a seat

To exercise the entry point alone, feed it a synthetic `Stop`. The event shape
is the one the scratch probe captured: `session_id` and `prompt_id` as UUIDs,
`cwd`, `stop_hook_active` and `last_assistant_message`. Run this from the
repository root; it leaves two temporary directories behind.

```sh
evidence=$(mktemp -d)
event='{"hook_event_name":"Stop","cwd":"'"$PWD"'","session_id":"00000000-0000-4000-8000-000000000301","prompt_id":"00000000-0000-4000-8000-000000000401","stop_hook_active":false,"last_assistant_message":"Handoff for example/example#7.\n\nEvidence: `'"$evidence"'/`\n\nTests: `scripts/tests/test_claude_stop_handoff_hook.py`"}'
printf '%s' "$event" | python3 scripts/claude-stop-handoff-hook.py check --checkout "$PWD"
state=$(mktemp -d)
printf '%s' "$event" | python3 scripts/claude-stop-handoff-hook.py stop --checkout "$PWD" --state "$state"
printf '%s' "$event" | python3 scripts/claude-stop-handoff-hook.py stop --checkout "$PWD" --state "$state"
cat "$state/stop-handoff.jsonl"
```

`check` prints one `EVIDENCE_FOLDER_UNSEALED` defect and exits 1. The first
`stop` prints a block, the second prints `{}`, and the receipts read `defects`
then `cap_reached`. Change `stop_hook_active` to `true` in the second event
and the receipt reads `second_stop` instead. A replay like this is candidate
evidence only: it does not show the entry is live on an installed seat.

## 6. Limits

- The check reads prose. A citation is an inline-code span, a bare absolute
  path, or a token inside a fenced block; anything else is not seen.
- It runs on Claude `Stop` only, and it never blocks an event that has no
  `prompt_id`.
- It hashes cited evidence to compare seals and stops at a size and file-count
  bound; past the bound it allows rather than guesses.
- An allowed Stop is not a verdict, a gate or acceptance.

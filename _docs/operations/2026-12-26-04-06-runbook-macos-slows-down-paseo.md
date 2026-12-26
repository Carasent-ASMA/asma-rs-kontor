# Is macOS slowing down Paseo?

> **Date:** 2026-12-26 04:06
> **Status:** 🟡 In Review
> **Author:** Kontor delivery seat — ASMA-9817
> **Category:** runbook
> **Scope:** The Paseo service, `kontord`, the OpenCode service and the sccache server on macOS
> **Summary:** Recognise the slowdown, run one read-only check, back up and repair the start file, restart the Mac, check again and undo.

---

## When to Load

Load this guide when New chat says "The host did not answer", builds crawl
although Activity Monitor shows a free processor, or Paseo and its helpers feel
slow on a Mac.

Do NOT load it to change another service or to check Linux or Windows. The
check runs only on macOS.

---

## Recognise the problem

When launchd starts a job without `ProcessType`, macOS gives it light resource
limits and throttles its CPU usage and I/O bandwidth. Everything the job starts
inherits that limit. `ProcessType` = `Interactive` removes the limit.

Measured on one Mac on 2026-12-26 with `ps -o pri`:

| Program | Priority |
| --- | --- |
| Paseo service after the repair, and OpenCode after its own restart | 31 |
| Paseo service, `kontord` and `sccache` server without `ProcessType` | 20 |
| A job with `ProcessType` = `Background` | 4 |

A program under heavy load can show a lower number for a moment. The check
takes up to five readings, uses the ones that succeed and uses the highest for
each program, so 31 is normal and 20 or 4 shows the limit.

This was measured on one Mac. The Paseo desktop app's built-in service was not
tested.

## 1. Run the check

From the repository root in Terminal:

```sh
python3 -I operations/scripts/macos-priority-check.py
```

The check is read-only. It never changes or restarts anything, and it finishes
within ten seconds. If one reading of the process list fails, it uses the
readings that succeeded. It finds the Paseo service, `kontord`, the OpenCode
service (`opencode serve`) and the sccache server by what runs, not by one
launchd label. For each it prints normal, slowed down by macOS or not running,
with one sentence to follow. It does not print command arguments, user names,
paths or environment values.

| Exit code | Meaning |
| --- | --- |
| `0` | Nothing is slowed |
| `1` | Something is slowed down by macOS |
| `2` | No reading succeeded, an unknown argument was given, or the system is not macOS |

## 2. Repair the start file

**Save your work first. Restarting the Mac stops all apps and chats.** In older
Kontor versions, a saved project must be saved again after the Mac restart
(ASMA-9387).

The start file of the Paseo or `kontord` job is in `~/Library/LaunchAgents`.
It is the file whose `ProgramArguments` runs `paseo daemon run` or
`kontor-daemon`. `kontord` uses little processor time, so repairing Paseo
matters most. A production deploy can pin the checksum of `kontord`'s start
file (`verify_guarded_target` in [`scripts/kontor-deploy.py`](../../scripts/kontor-deploy.py)).
Changing the file changes that checksum, so update the pin in the
[deploy runbook](../../operations/DEPLOY-READBACK-ROLLBACK.md) too.

Check the start file and back it up only if it is good:

```sh
plist="$HOME/Library/LaunchAgents/<start-file>.plist"
plutil -lint "$plist" && cp -pn "$plist" "$plist.bak"
```

If `plutil -lint` does not end with `OK`, the start file was already damaged;
stop and ask for help. `cp -pn` keeps an existing backup, so a second run does
not overwrite the first backup.

Now add `ProcessType` and check the file again:

```sh
plutil -replace ProcessType -string Interactive "$plist"
plutil -lint "$plist"
```

`plutil -replace` adds `ProcessType` or replaces an existing entry, and keeps
the file format. If `plutil -lint` does not end with `OK`, copy the checked
backup back and stop:

```sh
plutil -lint "$plist.bak" && cp -p "$plist.bak" "$plist"
```

If the backup check does not end with `OK`, nothing is copied; ask for help.

When the check after `plutil -replace` ends with `OK`, restart the Mac. launchd
reads the start file at login. After the Mac starts again, run the check again
(section 4).

## 3. Helper programs

Restarting the Mac also restarts OpenCode and sccache. Logging out is not
enough: both keep running then. Only if the check still shows one of them as
slowed, restart it from Terminal: `opencode service restart` keeps the address
and password (running workers go on by themselves, but Paseo shows them as
"error" and refuses messages until their work ends; do not start replacements),
and `sccache --stop-server` only when nobody is building (compile steps running
at that moment fail; the next build starts a new server).

## 4. Check again

Run the same check again after the Mac restart. Every running program should
now say normal. If OpenCode or sccache still says slowed down by macOS, follow
section 3. If Paseo or `kontord` still says slowed down by macOS, check that
`plutil -lint` ended with `OK` and that you edited the right start file.

## Undo

Restoring the backup also needs a Mac restart, so save your work first: all apps
and chats stop. Set `plist` again in this Terminal window; do not rely on an
older window. Check the backup first and copy it only when the check passed:

```sh
plist="$HOME/Library/LaunchAgents/<start-file>.plist"
plutil -lint "$plist.bak" && cp -p "$plist.bak" "$plist"
```

If this check does not end with `OK`, nothing was changed; do not restart, ask
for help. When it ends with `OK`, check the restored start file:

```sh
plutil -lint "$plist"
```

If `plutil -lint "$plist"` does not end with `OK`, do not restart; ask for help.
Otherwise restart the Mac and run the check again. The restored start file
applies the old limit when the job starts.

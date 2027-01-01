# Adopt the unified project configuration release

Use this runbook to move the ASMA Mac from an older launch setting and
separate configuration copies to the registered catalog folder at
`/Volumes/Kontor4T/fleet/catalog/config`. Stop if K4T is unavailable; never
create a local substitute. The operator who owns the host authorizes the
release and records its target, backup, revision and readback.

1. **Verify the target and permissions.** Confirm `kontor config resolve`
   names `/Volumes/Kontor4T/fleet/catalog/config` with the ASMA identity, and
   confirm the release artifacts, backup directory, catalog folder and user
   `~/Library/LaunchAgents` folder are owned by the operator and not
   writable by group or others.
2. **Back up recoverably.** Copy the installed binaries, build record,
   launchd plist, catalog config folder, prompt activation record and plugin
   reference into a new private directory outside every project folder. Keep
   old config directories (`~/.local/share/kontor/asma-config/*`,
   `~/.config/asma/*`) and credentials untouched.
3. **Reconcile without overwrites.** Compare the registered catalog folder
   with the old service folder and legacy prompt folder. Copy an active custom
   `packs/session-prompts.yml` only when the catalog folder has none, and copy
   a daemon-only `orchestration/pr-keeper.yml` only when absent. Keep the
   active prompt bytes unchanged; re-point the activation record to the
   catalog folder with the same revision and `--expected-active` fence.
   Reserve catalog versions for shared settings such as `workflow-pack.yml`.
4. **Install the release.** Build the `kontor`, `kontor-daemon` and
   `kontor-mcp` binaries from the verified release commit with
   `cargo build --release --locked`. Stage them beside the installed paths,
   verify SHA-256 digests and modes, then replace them atomically. Update the
   workflow pack pin, render and check the skills; build and install the
   workflow/ASMA CLI wheel from the matching catalog checkout. Install or
   upgrade the Paseo plugin through `paseo plugin install`/`reload` or its
   supported install entry point, backing up the recorded plugin path first.
5. **Remove stale launch settings.** In the daemon LaunchAgent, remove a
   stale `--config-dir` pointing at an old copy (and any conflicting
   `KONTOR_CONFIG_DIR` environment entry), preserving the state root, port,
   guard wrapper and log paths. Reload the job only after staging the new
   binary and plist. The daemon and service tools then select the registered
   folder; a legacy own-copy job remains supported until explicitly migrated.
6. **Verify readback.** Require `kontor config status` and `validate` to report
   the registered folder, matching snapshot/prompt/daemon/service hashes and
   no unexplained drift. Check `kontor config show` and `diff` never print
   secret values. Verify the daemon process arguments, realm readback, Paseo
   plugin running status, prompt revision for bound Paseo projects and
   workflow pack check. Exercise a disposable `kontor config trial run` and
   compare installed config/state hashes before and after.
7. **Roll back on failure.** Restore the backed-up binaries, plist, plugin
   reference, catalog folder files and prompt active record at their original
   paths without overwriting unrelated state, reload the daemon and verify
   the realm. `kontor config rollback --snapshot`/`--prompt-revision` is the
   supported configuration-level rollback; it keeps the current bytes as a
   retained snapshot first and reports pending daemon restart.

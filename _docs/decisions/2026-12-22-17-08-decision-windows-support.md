# Support Kontor on Windows through WSL2 with a native Paseo plugin

> **Status:** Accepted
>
> **Approved by:** Configured platform owner on 2026-12-22 20:01 CET
>
> **Date:** 2026-12-22 17:08 CET
>
> **Authority:** Configured platform owner
>
> **Scope:** Supported Windows host boundary for `kontord`, the `kontor` CLI, Python pack tooling and the native Paseo plugin. It does not govern other operating systems, fleet eligibility, credentials or account mappings.
>
> **Supersedes:** none
>
> **Publication class:** P

## Context

Windows contributors can run the Kontor Paseo plugin installer and
session-prompt flow natively, but the Kontor CLI and daemon use Unix-only
filesystem APIs, the project publishes no Windows build target or release
binary, and a host without Rust, MSVC or WSL2 cannot build them. The native
Windows plugin also failed to read a selected config folder and its session
prompts: path `lstat()` reported device `0` while the opened handle reported the
volume serial, and `O_NOFOLLOW` is undefined on Windows. The plugin therefore
refused every file as changed while it was being read and kept built-in default
prompts.

A Windows host also needs an explicit rule for where its configuration lives:
the repository's tracked `config/` remains the shared project policy, while a
machine may legitimately select a private, git-ignored folder copied from the
latest policy plus machine-local files such as `host.yml`. Git for Windows
defaults to CRLF checkout, while the prompt resolver refuses CR bytes, so
tracked YAML needs an LF checkout contract.

## Decision

<a id="DEC-01"></a>

`kontord` and the `kontor` CLI are supported on Windows only through WSL2.
Native Windows execution of `kontord` and the `kontor` CLI is not supported;
there is no native Windows build or release artifact. Python `scripts/pack.py`
is not qualified natively on Windows by this decision and should run in WSL2;
this decision does not claim it is Unix-only.

The plugin installer (`install.mjs`), `session-prompts.mjs`
preview/activate/status commands and selected config-folder/session-prompt
loading are supported natively on Windows with Node, without `kontord` or
WSL2; they must work with an explicitly selected config folder. Other plugin
paths are outside this fix and need follow-up before claiming full plugin
qualification: `server/codex-usage.ts` and `server/claude-usage.ts` compare
path `lstat` dev/ino with opened handle `fstat`, and
`server/project-identity.ts` loses `O_NOFOLLOW` where the flag is undefined.

Configuration-folder selection is always explicit: pass an absolute resolved
path with `--config-dir` or `KONTOR_CONFIG_DIR`, with `--config-dir` taking
precedence. A private, git-ignored config folder is a valid selection for one
machine or user. Tracked `config/` remains the shared project policy; a private
selection does not replace or change that shared policy.

YAML checkout is LF. The repository `.gitattributes` marks `*.yml` and
`*.yaml` as `text eol=lf`; consuming projects' config YAML must enforce the
same (the ASMA-modules follow-up adds that file for its config YAML).

Plugin file reads must preserve the regular-file, size bound, symlink/no-follow
and swap protections on POSIX and Windows. On Windows this includes the path
`lstat()` device-`0` versus handle volume-serial mismatch, the absence of
`O_NOFOLLOW`, and filesystems with no file ids (inode `0` refused rather than
accepted on size and time); the reader must not weaken POSIX `O_NOFOLLOW` or
device/inode identity checks to make Windows pass.

## Consequences

Windows contributors run `kontord`, the `kontor` CLI and `scripts/pack.py`
from a WSL2 Linux distribution. The WSL2 config folder belongs on the Linux
filesystem home; `/mnt/<drive>` paths are unqualified because DrvFs mode
emulation conflicts with owner-only checks. They can still run the supported
native Windows plugin installer and session-prompt flow for Paseo-direct
sessions, selecting a config folder by its absolute Windows path.

Each side, WSL2 and native Windows, selects its own absolute config folder and
keeps its own Paseo home. Sharing one config folder or one Paseo state across
that boundary is not qualified. No native Windows Rust build, CI target or
release asset is required.

Plugin limits remain fail-closed on Windows:

- Scoped-permission goals and pinned dispositions require POSIX uid and file
  mode checks and fail closed (`invalid`, `registered: false`).
- Owner-only file modes do nothing on Windows; privacy comes from the profile
  ACL.
- A transient `EPERM`/`EBUSY` rename failure from antivirus or an indexer can
  refuse a write without corruption; rerun the operation.

The setup, configuration and plugin documents must describe the WSL2-only CLI
boundary, the native plugin-only boundary, explicit config-folder selection,
the private-folder versus tracked-policy distinction and the Windows plugin
limits. Future native Windows support requires a new decision that supersedes
this one and addresses the Unix-only filesystem calls, platform assumptions,
build target, CI and release qualification.

If this decision is superseded, update `_docs/SETUP-A-PROJECT.md`,
`_docs/CONFIGURATION.md`, `config/examples/README.md`,
`apps/paseo-plugin/README.md` and the decision index.

## Alternatives considered

**Native Windows port of `kontord` and the `kontor` CLI.** The Unix-only
filesystem and process APIs span multiple crates, there is no Windows build
target or release binary, and only the publication workflow exists in CI. This
would be a broad port with a new qualification burden, including native
qualification of `scripts/pack.py`; the reporting host could not build or run a
candidate. WSL2 gives the same supported POSIX environment without a second
platform contract.

**Share one config folder or Paseo home across WSL2 and Windows.** The two
sides see different absolute paths and filesystem semantics; `/mnt/<drive>`
mode emulation conflicts with owner-only checks. Separate explicit selections
keep the boundary clear.

**Disable session prompts on the Windows plugin.** This would avoid the file
reader defect but remove a supported native Paseo plugin path that works
without the daemon and only needs a correct cross-platform identity check.

**Treat a private config folder as the new shared policy.** That would split
project policy across machines and lose the reviewed repository source.
Private folders stay local selections; tracked `config/` stays the shared
policy.

## Evidence

The decision is based on the Windows support issue's 2026-12-21/22 evidence
(`aa40c4737eda636a665d5d89261d8203c7112a14` and `5229d67a83b41881e2ce181e3cc4b83fb106a8c3`):
besides the five Unix-only files in `crates/kontor-cli` (`local/project_init.rs`,
`local/git_policy/worktree.rs`, `local/git_policy/worktree/task.rs`,
`local/git_policy/worktree/task/intent.rs`, `local/git_policy/worktree/task/lfs.rs`),
unconditional Unix imports remain in
`crates/kontor-fleet-activation/src/lib.rs:24` and
`crates/kontor-daemon/src/fleet.rs:27`. Other crates use Unix-only code behind
`cfg(unix)`/`cfg(target_os = "macos")` or in tests, including the
`kontor-accounts` and `kontor-catalog` hits. Workspace `rustix` enables `fs`
and `process` unconditionally (`Cargo.toml:67`,
`crates/kontor-cli/Cargo.toml:22`). The only workflow is
`.github/workflows/publication-branch-title.yml`, and GitHub releases v0.2.0
through v0.3.0 have no assets.

The native plugin reader failure is recorded at
`apps/paseo-plugin/server/session-prompts.ts`: path `lstat()` device `0` versus
handle volume serial and undefined `O_NOFOLLOW`. The implementation on this
branch fixes `readBounded` and adds
`apps/paseo-plugin/test/session-prompts-read-bounded.test.ts` and
`apps/paseo-plugin/test/session-prompts-windows.test.ts`, which simulate the
Windows device-`0`/volume-serial mismatch, undefined `O_NOFOLLOW`, inode `0`,
size/time in-place changes and the full setup/status/catalog flow on a POSIX
host and pin the POSIX no-follow, size and swap refusals. The repository
`.gitattributes` enforces `text eol=lf` for `*.yml` and `*.yaml`; all tracked
YAML files are already LF. Independent QA/AUD review and a live Windows host
readback remain required before the change is qualified.

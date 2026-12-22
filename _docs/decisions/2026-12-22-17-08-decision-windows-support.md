# Support Kontor on Windows through WSL2 with a native Paseo plugin

> **Status:** Proposed
>
> **Date:** 2026-12-22 17:08 CET
>
> **Authority:** Configured platform owner
>
> **Scope:** Supported Windows host boundary for `kontord`, the `kontor` CLI and the native Paseo plugin. It does not govern other operating systems, fleet eligibility, credentials or account mappings.
>
> **Supersedes:** none
>
> **Publication class:** P

## Context

Windows contributors can run the Kontor Paseo plugin natively, but the Kontor
CLI and daemon use Unix-only filesystem APIs, the project publishes no Windows
build target or release binary, and a host without Rust, MSVC or WSL2 cannot
build them. The native Windows plugin also failed to read a selected config
folder and its session prompts: path `lstat()` reported device `0` while the
opened handle reported the volume serial, and `O_NOFOLLOW` is undefined on
Windows. The plugin therefore refused every file as changed while it was being
read and kept built-in default prompts.

A Windows host also needs an explicit rule for where its configuration lives:
the repository's tracked `config/` remains the shared project policy, while a
machine may legitimately select a private, git-ignored folder copied from the
latest policy plus machine-local files such as `host.yml`.

## Decision

<a id="DEC-01"></a>

`kontord` and the `kontor` CLI (including the pack tooling that runs through
them) are supported on Windows only through WSL2. Native Windows execution of
`kontord` and the `kontor` CLI is not supported; there is no native Windows
build or release artifact.

The native Windows Paseo plugin is supported without `kontord` or WSL2. Its
installer, `session-prompts.mjs` preview/activate/status commands and plugin
session-prompt loading must work on Windows with an explicitly selected config
folder.

Configuration-folder selection is always explicit: pass an absolute resolved
path with `--config-dir` or `KONTOR_CONFIG_DIR`, with `--config-dir` taking
precedence. A private, git-ignored config folder is a valid selection for one
machine or user. Tracked `config/` remains the shared project policy; a private
selection does not replace or change that shared policy.

Plugin file reads must preserve the regular-file, size bound, symlink/no-follow
and swap protections on POSIX and Windows. On Windows this includes the path
`lstat()` device-`0` versus handle volume-serial mismatch and the absence of
`O_NOFOLLOW`; the reader must not weaken POSIX `O_NOFOLLOW` or device/inode
identity checks to make Windows pass.

## Consequences

Windows contributors run the CLI, daemon and pack commands from a WSL2 Linux
distribution with an absolute config path visible to WSL2. They can still run
Paseo and the Kontor Paseo plugin natively on Windows for Paseo-direct sessions
and session prompts, selecting the same config folder by its absolute Windows
path. No native Windows Rust build, CI target or release asset is required.

The setup, configuration and plugin documents must describe the WSL2-only CLI
boundary, the native plugin-only boundary, explicit config-folder selection and
the private-folder versus tracked-policy distinction. Future native Windows
support requires a new decision that supersedes this one and addresses the
Unix-only filesystem calls, platform assumptions, build target, CI and release
qualification.

If this decision is superseded, update `_docs/SETUP-A-PROJECT.md`,
`_docs/CONFIGURATION.md`, `config/examples/README.md`,
`apps/paseo-plugin/README.md` and the decision index.

## Alternatives considered

**Native Windows port of `kontord` and the `kontor` CLI.** The Unix-only
filesystem and process APIs, missing Windows build target, missing CI and
absent release binaries make this a broad port with a new qualification
burden; the reporting host could not build or run a candidate. WSL2 gives the
same supported POSIX environment without a second platform contract.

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
unconditional Unix filesystem imports in `crates/kontor-cli`, no Windows build
or release assets, and the `readBounded` refusal in
`apps/paseo-plugin/server/session-prompts.ts`. The implementation on this branch
fixes `readBounded` and adds `apps/paseo-plugin/test/session-prompts-read-bounded.test.ts`
and `apps/paseo-plugin/test/session-prompts-windows.test.ts`, which simulate
the Windows device-`0`/volume-serial mismatch and undefined `O_NOFOLLOW` on a
POSIX host and pin the POSIX no-follow, size and swap refusals. Independent
QA/AUD review and a live Windows host readback remain required before the
change is qualified.

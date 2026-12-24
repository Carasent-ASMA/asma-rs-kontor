//! Read-only Git invocations with optional locks disabled.
//!
//! Callers run these sequentially inside their own worker (at most eight
//! worker threads), so no single refresh starts more than eight Git processes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn base_command() -> Command {
    let mut command = Command::new("git");
    // A caller's inherited Git context must not redirect this selected
    // workspace to another repository, index or object store.
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null());
    command
}

fn command() -> Command {
    let mut command = base_command();
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// A read-only Git command in one worktree that cannot refresh the index,
/// recurse into submodules or follow the caller's Git environment.
pub(crate) fn read_only(cwd: &Path) -> Command {
    let mut command = command();
    command
        .arg("-C")
        .arg(cwd)
        .args(["-c", "submodule.recurse=false"])
        .args(["-c", "fetch.recurseSubmodules=false"]);
    command
}

/// A Git command in one worktree that may change refs, the index or files.
/// Submodule recursion stays off so a chosen repository is the only one
/// changed by its own command.
pub(crate) fn write(cwd: &Path) -> Command {
    let mut command = base_command();
    command
        .arg("-C")
        .arg(cwd)
        .args(["-c", "submodule.recurse=false"])
        .args(["-c", "fetch.recurseSubmodules=false"]);
    command
}

/// Run a read-only command in a worktree, returning stdout only on success.
pub(crate) fn worktree_stdout(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = command().arg("-C").arg(cwd).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Run a read-only command against one object store, returning stdout only on
/// success.
pub(crate) fn dir_stdout(store: &Path, args: &[&str]) -> Option<String> {
    let (success, stdout) = dir_result(store, args);
    success.then_some(stdout)
}

/// Run a read-only command against one object store, preserving stdout on
/// failure for fail-closed probes.
pub(crate) fn dir_result(store: &Path, args: &[&str]) -> (bool, String) {
    let mut git_dir = OsString::from("--git-dir=");
    git_dir.push(store.as_os_str());
    let Ok(output) = command().arg(git_dir).args(args).output() else {
        return (false, String::new());
    };
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// Resolve Git's absolute-or-worktree-relative path output.
pub(crate) fn resolve_git_path(worktree: &Path, value: &str) -> PathBuf {
    let path = Path::new(value.trim());
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        worktree.join(path)
    };
    joined.canonicalize().unwrap_or(joined)
}

//! Read-only Git invocations with optional locks disabled.
//!
//! Callers run these sequentially inside their own worker (at most eight
//! worker threads), so no single refresh starts more than eight Git processes.
//! Inherited variables that would point Git at another repository, index or
//! object store are removed; every other Git setting (identity, SSH command,
//! configuration) stays intact. Lazy fetching is disabled for reads only.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const FALLBACK_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

fn local_env_vars() -> &'static [String] {
    static VARS: OnceLock<Vec<String>> = OnceLock::new();
    VARS.get_or_init(|| {
        let mut probe = Command::new("git");
        probe
            .args(["rev-parse", "--local-env-vars"])
            .env_remove("JIRA_EMAIL")
            .env_remove("JIRA_API_TOKEN")
            .env_remove("JIRA_TOKEN")
            .stdin(Stdio::null());
        let output = probe.output();
        if let Ok(output) = output
            && output.status.success()
        {
            let names: Vec<String> = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .filter(|line| line.starts_with("GIT_"))
                .map(str::to_owned)
                .collect();
            if !names.is_empty() {
                return names;
            }
        }
        FALLBACK_LOCAL_ENV_VARS
            .iter()
            .map(|name| (*name).to_owned())
            .collect()
    })
}

fn base_command(read_only: bool) -> Command {
    let mut command = Command::new("git");
    for key in local_env_vars() {
        command.env_remove(key);
    }
    command.env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
    // Jira credentials stay in this process; no Git child inherits them.
    command.env_remove("JIRA_EMAIL");
    command.env_remove("JIRA_API_TOKEN");
    command.env_remove("JIRA_TOKEN");
    if read_only {
        command.env("GIT_NO_LAZY_FETCH", "1");
    } else {
        command.env_remove("GIT_NO_LAZY_FETCH");
    }
    command
}

fn command() -> Command {
    let mut command = base_command(true);
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// A read-only Git command in one worktree that cannot refresh the index,
/// recurse into submodules or follow the caller's local Git environment.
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
    let mut command = base_command(false);
    command
        .arg("-C")
        .arg(cwd)
        .args(["-c", "submodule.recurse=false"])
        .args(["-c", "fetch.recurseSubmodules=false"]);
    command
}

/// A Git command that may ask the person in the terminal: commit and push.
///
/// It keeps the environment plain Git gives a hook, minus every Jira
/// credential variable, and does not close stdin or create a background
/// process group when the person has a terminal. Without a terminal a network
/// command disables terminal prompts so nothing waits forever.
pub(crate) fn interactive(cwd: &Path, terminal: bool, network: bool) -> Command {
    let mut command = base_command(false);
    // Plain Git does not add these to a hook environment. A terminal command
    // inherits the person's stdin directly; a network command without a
    // terminal cannot prompt for a password or passphrase.
    command.env_remove("GIT_TERMINAL_PROMPT");
    let jira_names: Vec<OsString> = std::env::vars_os()
        .filter_map(|(name, _)| {
            name.to_str()
                .is_some_and(|text| text.starts_with("JIRA_"))
                .then_some(name)
        })
        .collect();
    for name in jira_names {
        command.env_remove(name);
    }
    if network && !terminal {
        command.env("GIT_TERMINAL_PROMPT", "0");
    }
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

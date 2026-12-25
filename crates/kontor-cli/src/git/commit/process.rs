//! Foreground Git processes for commit and push.
//!
//! With a terminal Git inherits the person's own stdin, stdout and stderr so
//! prompts, colours and progress work directly. Without one, the checkout
//! runner captures the complete output, closes stdin and never allows a
//! terminal or SSH prompt; failed hooks therefore show every line they wrote.

use std::io::IsTerminal as _;
use std::path::Path;
use std::time::Duration;

use super::super::checkout::process as runner;

const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(30);
const KEEPALIVE: &str =
    "ssh -o ServerAliveInterval=20 -o ServerAliveCountMax=30 -o TCPKeepAlive=yes";
const KEEPALIVE_BATCH: &str =
    "ssh -o BatchMode=yes -o ServerAliveInterval=20 -o ServerAliveCountMax=30 -o TCPKeepAlive=yes";

#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub code: i32,
    pub output: String,
    pub interrupted: bool,
    pub timed_out: bool,
}

impl Outcome {
    pub(super) fn success(&self) -> bool {
        self.code == 0 && !self.interrupted && !self.timed_out
    }
}

pub(super) fn is_terminal() -> bool {
    std::io::stdin().is_terminal()
}

fn outcome(result: runner::RunResult) -> Outcome {
    let mut output = result.stderr;
    if !result.stdout.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&result.stdout);
    }
    Outcome {
        code: result.code,
        output,
        interrupted: result.interrupted,
        timed_out: result.timed_out,
    }
}

/// Run Git for commit or push with plain Git's environment (minus Jira
/// credentials) and a keepalive SSH command unless the person configured one.
pub(super) fn run(repo: &Path, args: &[&str], envs: &[(&str, &str)], network: bool) -> Outcome {
    let terminal = is_terminal();
    let mut envs = envs.to_vec();
    if network && let Some((key, value)) = push_ssh_env(repo, terminal) {
        envs.push((key, value));
    }
    outcome(runner::interactive_git(repo, args, &envs, terminal))
}

/// Run a write command whose stdin carries bytes, such as literal pathspecs.
pub(super) fn run_input(repo: &Path, args: &[&str], input: &[u8]) -> Outcome {
    outcome(runner::write_git_with_input(repo, args, input))
}

/// A network fetch for the merged-pull-request guard, bounded by a timeout
/// and stopped at once on an interrupt.
pub(super) fn network_fetch(repo: &Path, args: &[&str]) -> Outcome {
    let mut envs = Vec::new();
    if let Some((key, value)) = push_ssh_env(repo, false) {
        envs.push((key, value));
    }
    outcome(runner::network_git_timeout(
        repo,
        args,
        &envs,
        NETWORK_TIMEOUT,
    ))
}

/// Check a remote even after Ctrl+C, without a terminal prompt and with a
/// timeout.
pub(super) fn remote_check(repo: &Path, args: &[&str]) -> Outcome {
    let mut envs = Vec::new();
    if let Some((key, value)) = push_ssh_env(repo, false) {
        envs.push((key, value));
    }
    outcome(runner::remote_git(repo, args, &envs, VERIFY_TIMEOUT))
}

/// Keep SSH alive during long hooks unless the person chose their own SSH
/// command. Without a terminal SSH must never ask for input.
pub(super) fn push_ssh_env(repo: &Path, terminal: bool) -> Option<(&'static str, &'static str)> {
    if std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some() {
        return None;
    }
    let configured = runner::read_git(repo, &["config", "--get", "core.sshCommand"], false);
    if configured.success() && !configured.stdout.trim().is_empty() {
        return None;
    }
    Some((
        "GIT_SSH_COMMAND",
        if terminal { KEEPALIVE } else { KEEPALIVE_BATCH },
    ))
}

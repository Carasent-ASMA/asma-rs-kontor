//! Fetch the configured base branch from `origin` for new task branches.
//!
//! Shared by `kontor git branch create`, `kontor git checkout -b` and
//! `kontor worktree add`. The fetch is bounded by the network command timeout
//! in `checkout::process` and may be stopped by Ctrl+C; it updates only the
//! configured tracking ref and resolves the exact fetched commit.

use std::path::Path;
use std::time::Duration;

use super::checkout::process::{self, RunResult, display_command, say};

pub(crate) const DEFAULT_REMOTE: &str = "origin";

pub(crate) enum FetchFailure {
    Interrupted,
    Message(String),
}

const MAX_FETCH_ATTEMPTS: u32 = 4;
const RETRY_DELAY_MS: u64 = 100;
const RETRYABLE_FETCH_MARKERS: &[&str] = &["cannot lock ref", "unable to update local ref"];

/// Fetch `refs/heads/<base_branch>` into `refs/remotes/origin/<base_branch>`
/// and return the exact fetched commit. A dry run prints the fetch command and
/// returns the tracking ref without touching the network or refs.
pub(crate) fn fetch_base_commit(
    repo_path: &Path,
    base_branch: &str,
    dry_run: bool,
    verbose: bool,
    request: &str,
) -> Result<String, FetchFailure> {
    let tracking_ref = format!("refs/remotes/{DEFAULT_REMOTE}/{base_branch}");
    let refspec = format!("refs/heads/{base_branch}:{tracking_ref}");
    let args = [
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        DEFAULT_REMOTE,
        refspec.as_str(),
    ];
    if dry_run {
        say(display_command(repo_path, &args));
        return Ok(tracking_ref);
    }
    let mut last: Option<RunResult> = None;
    for attempt in 1..=MAX_FETCH_ATTEMPTS {
        if process::interrupted() {
            return Err(FetchFailure::Interrupted);
        }
        let result = process::network_git(repo_path, &args, verbose);
        if result.interrupted || process::interrupted() {
            return Err(FetchFailure::Interrupted);
        }
        if result.success() {
            let revision = format!("{tracking_ref}^{{commit}}");
            let resolved =
                process::read_git(repo_path, &["rev-parse", "--verify", &revision], false);
            let commit = resolved.stdout.trim().to_owned();
            if !resolved.success()
                || commit.len() != 40
                || !commit
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(FetchFailure::Message(format!(
                    "Cannot resolve the freshly fetched {base_branch} commit"
                )));
            }
            return Ok(commit);
        }
        let retryable = RETRYABLE_FETCH_MARKERS
            .iter()
            .any(|marker| result.stderr.to_lowercase().contains(marker));
        last = Some(result);
        if !retryable || attempt == MAX_FETCH_ATTEMPTS {
            break;
        }
        std::thread::sleep(Duration::from_millis(RETRY_DELAY_MS * u64::from(attempt)));
    }
    let detail = last
        .as_ref()
        .map(|result| bounded_fetch_error(&result.stderr))
        .unwrap_or_default();
    let mut message =
        format!("Cannot create {request}: failed to refresh {DEFAULT_REMOTE}/{base_branch}");
    if !detail.is_empty() {
        message.push_str(&format!(". git fetch failed:\n{detail}"));
        message.push_str("\nResolve the git error above, then retry.");
    } else {
        message.push_str("\nCheck origin and network access, then retry.");
    }
    Err(FetchFailure::Message(message))
}

fn bounded_fetch_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let tail = lines[lines.len().saturating_sub(8)..].join("\n");
    let bounded: String = if tail.chars().count() > 1200 {
        let tail_chars: Vec<char> = tail.chars().collect();
        format!(
            "...{}",
            tail_chars[tail_chars.len() - 1200..]
                .iter()
                .collect::<String>()
        )
    } else {
        tail
    };
    redact_url_credentials(&bounded)
}

fn redact_url_credentials(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find("://") {
        result.push_str(&rest[..index + 3]);
        rest = &rest[index + 3..];
        let credential_len = rest.find(|character: char| {
            character == '@' || character == '/' || character.is_whitespace()
        });
        if let Some(at) = credential_len
            && rest.as_bytes().get(at) == Some(&b'@')
            && at > 0
        {
            result.push_str("***@");
            rest = &rest[at + 1..];
        }
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_detail_is_preserved_in_fetch_error() {
        let detail = bounded_fetch_error("network command timed out after 100 ms");
        assert!(detail.contains("timed out after 100 ms"), "{detail}");
    }
}

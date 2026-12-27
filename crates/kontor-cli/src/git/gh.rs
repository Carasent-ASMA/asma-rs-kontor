//! The `gh` program seam: environment login choice, bounded execution,
//! terminal-safe GitHub text and the GitHub repository slug.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::checkout::process as runner;

pub(super) const GH_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const GH_RECOVERY_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const PR_VIEW_FIELDS: &str =
    "number,url,title,body,headRefName,headRefOid,baseRefName,state,isDraft,mergeStateStatus";
const GH_AUTH_TIMEOUT: Duration = Duration::from_secs(30);
const TOKEN_VARS: [&str; 3] = ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"];

#[derive(Debug, Default)]
pub(super) struct GhOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub interrupted: bool,
    pub timed_out: bool,
}

impl GhOutput {
    pub(super) fn success(&self) -> bool {
        self.code == 0 && !self.interrupted && !self.timed_out
    }

    pub(super) fn detail(&self) -> String {
        first_line(&self.stderr)
            .or_else(|| first_line(&self.stdout))
            .unwrap_or_default()
    }
}

pub(super) enum GhCall {
    Output(GhOutput),
    Missing,
    Interrupted,
}

fn trimmed_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub(super) fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(safe_text)
}

/// Strip terminal control characters (they become spaces) and remove any
/// GitHub token from the environment from text that came from GitHub.
pub(super) fn safe_text(text: &str) -> String {
    let mut result: String = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    for name in TOKEN_VARS {
        if let Some(token) = trimmed_env(name) {
            result = result.replace(&token, "[redacted]");
        }
    }
    result
}

pub(super) fn find_gh() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&paths) {
        let candidate = directory.join("gh");
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        return Some(candidate);
    }
    None
}

fn apply_environment(command: &mut Command, changes: &[(String, Option<String>)]) {
    for (name, value) in changes {
        match value {
            Some(value) => {
                command.env(name, value);
            }
            None => {
                command.env_remove(name);
            }
        }
    }
}

fn auth_status(gh: &Path, recover: bool) -> (bool, bool) {
    let mut command = Command::new(gh);
    command.arg("auth").arg("status");
    for name in TOKEN_VARS {
        command.env_remove(name);
    }
    let result = runner::run_program(command, GH_AUTH_TIMEOUT, recover);
    let interrupted = result.interrupted || (!recover && runner::interrupted());
    (result.success() && !interrupted, interrupted)
}

/// The login choice of the present command, from the environment only:
/// interactive gh auth status first, else GH_TOKEN, else GITHUB_TOKEN, else
/// COPILOT_GITHUB_TOKEN.
fn environment(gh: &Path, recover: bool) -> Result<Vec<(String, Option<String>)>, ()> {
    let (interactive, interrupted) = auth_status(gh, recover);
    if interrupted && !recover {
        return Err(());
    }
    if interactive {
        return Ok(TOKEN_VARS
            .iter()
            .map(|name| ((*name).to_owned(), None))
            .collect());
    }
    let gh_token = trimmed_env("GH_TOKEN");
    let github_token = trimmed_env("GITHUB_TOKEN");
    let copilot_token = trimmed_env("COPILOT_GITHUB_TOKEN");
    if let Some(token) = gh_token {
        return Ok(vec![
            ("GH_TOKEN".to_owned(), Some(token)),
            ("GITHUB_TOKEN".to_owned(), None),
        ]);
    }
    if let Some(token) = github_token {
        return Ok(vec![
            ("GITHUB_TOKEN".to_owned(), Some(token)),
            ("GH_TOKEN".to_owned(), None),
        ]);
    }
    if let Some(token) = copilot_token {
        return Ok(vec![
            ("GH_TOKEN".to_owned(), Some(token.clone())),
            ("GITHUB_TOKEN".to_owned(), Some(token)),
        ]);
    }
    Ok(Vec::new())
}

pub(super) fn call_gh(arguments: &[String], timeout: Duration, recover: bool) -> GhCall {
    let Some(gh) = find_gh() else {
        return GhCall::Missing;
    };
    if !recover && runner::interrupted() {
        return GhCall::Interrupted;
    }
    let Ok(changes) = environment(&gh, recover) else {
        return GhCall::Interrupted;
    };
    if !recover && runner::interrupted() {
        return GhCall::Interrupted;
    }
    let mut command = Command::new(&gh);
    command.args(arguments);
    apply_environment(&mut command, &changes);
    let result = runner::run_program(command, timeout, recover);
    let interrupted = result.interrupted || (!recover && runner::interrupted());
    GhCall::Output(GhOutput {
        code: result.code,
        stdout: result.stdout,
        stderr: result.stderr,
        interrupted,
        timed_out: result.timed_out,
    })
}

pub(super) fn format_command(arguments: &[String]) -> String {
    let shown: Vec<String> = arguments.iter().map(|arg| safe_text(arg)).collect();
    format!("gh {}", shown.join(" "))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoSlugError {
    NoRemote,
    Unparsable,
    NotGithub,
    InvalidSlug,
}

fn parse_repo_url(url: &str) -> Option<(String, String)> {
    let value = url.trim();
    if let Some(rest) = value.strip_prefix("git@")
        && let Some(colon) = rest.find(':')
    {
        let host = &rest[..colon];
        let path = &rest[colon + 1..];
        if !host.is_empty() && !path.is_empty() {
            return Some((host.to_owned(), path.to_owned()));
        }
    }
    if let Some(rest) = value.strip_prefix("https://")
        && let Some((authority, path)) = rest.split_once('/')
    {
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let path = path.trim_start_matches('/');
        if !host.is_empty() && !path.is_empty() {
            return Some((host.to_owned(), path.to_owned()));
        }
    }
    None
}

/// The `owner/name` GitHub slug of `origin`, using the same URL forms and
/// failure classes as the present command.
pub(super) fn resolve_github_repo(repo_path: &Path) -> Result<String, RepoSlugError> {
    let result = runner::read_git(repo_path, &["remote", "get-url", "origin"], false);
    if !result.success() || result.stdout.trim().is_empty() {
        return Err(RepoSlugError::NoRemote);
    }
    let (host, path) = parse_repo_url(result.stdout.trim()).ok_or(RepoSlugError::Unparsable)?;
    let host = host.to_ascii_lowercase();
    if host != "github.com" && host != "www.github.com" {
        return Err(RepoSlugError::NotGithub);
    }
    let slug = path.strip_suffix(".git").unwrap_or(&path).trim_matches('/');
    if slug.is_empty() || !slug.contains('/') {
        return Err(RepoSlugError::InvalidSlug);
    }
    Ok(slug.to_owned())
}

pub(super) fn slug_warning(repo_path: &Path, error: RepoSlugError) -> String {
    let path = repo_path.display();
    match error {
        RepoSlugError::NoRemote => format!("Cannot resolve git remote for repo: {path}"),
        RepoSlugError::Unparsable => format!("Cannot parse remote URL for repo: {path}"),
        RepoSlugError::NotGithub => format!("Remote host is not GitHub for repo: {path}"),
        RepoSlugError::InvalidSlug => {
            format!("Cannot parse GitHub owner/repo from remote for repo: {path}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn github_time_limits_are_bounded_and_use_a_short_test_parameter() {
        assert_eq!(GH_TIMEOUT, Duration::from_secs(120));
        assert_eq!(GH_RECOVERY_TIMEOUT, Duration::from_secs(30));
        assert_eq!(GH_AUTH_TIMEOUT, Duration::from_secs(30));
        for recover in [false, true] {
            let mut command = Command::new("sleep");
            command.arg("120");
            let started = Instant::now();
            let result = runner::run_program(command, Duration::from_millis(100), recover);
            assert_eq!(result.code, 124);
            assert!(result.timed_out);
            assert!(
                result
                    .stderr
                    .contains("network command timed out after 100 ms"),
                "{}",
                result.stderr
            );
            assert!(started.elapsed() < Duration::from_secs(60));
        }
    }
}

//! Push target selection, upstream inspection and push execution for one
//! repository.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::super::checkout::process;
use super::process::{self as git_process, Outcome};

const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Default)]
pub(super) struct RemoteConfig {
    values: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl RemoteConfig {
    fn values(&self, remote: &str, field: &str) -> &[String] {
        self.values
            .get(remote)
            .and_then(|fields| fields.get(field))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

fn read_remote_config(repo_path: &Path, verbose: bool) -> RemoteConfig {
    // Verbose output would print `remote.<name>.url`, which can carry a
    // password; show the command only and keep the value private.
    if verbose {
        super::say(process::display_command(
            repo_path,
            &["config", "--get-regexp", r"^remote\."],
        ));
    }
    let result = process::read_git(repo_path, &["config", "--get-regexp", r"^remote\."], false);
    let mut config = RemoteConfig::default();
    if !result.success() {
        return config;
    }
    for line in result.stdout.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let Some(key) = key.strip_prefix("remote.") else {
            continue;
        };
        let Some((name, field)) = key.rsplit_once('.') else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        config
            .values
            .entry(name.to_owned())
            .or_default()
            .entry(field.to_ascii_lowercase())
            .or_default()
            .push(value.to_owned());
    }
    config
}

fn sends_branch_to_itself(refspecs: &[String], branch: &str) -> bool {
    if branch.is_empty() {
        return false;
    }
    let reference = format!("refs/heads/{branch}");
    for refspec in refspecs {
        let stripped = refspec.strip_prefix('+').unwrap_or(refspec);
        let (source, destination) = match stripped.split_once(':') {
            Some((source, destination)) => (
                source,
                if destination.is_empty() {
                    source
                } else {
                    destination
                },
            ),
            None => (stripped, stripped),
        };
        let target = if source == "HEAD" {
            if destination == "HEAD" {
                reference.clone()
            } else {
                destination.to_owned()
            }
        } else if let Some((prefix, suffix)) = source.split_once('*') {
            if reference.starts_with(prefix) && reference.ends_with(suffix) {
                let middle = &reference[prefix.len()..reference.len() - suffix.len()];
                destination.replacen('*', middle, 1)
            } else {
                String::new()
            }
        } else if source == reference || source == branch {
            destination.to_owned()
        } else {
            String::new()
        };
        let target = if !target.is_empty() && !target.starts_with("refs/") {
            format!("refs/heads/{target}")
        } else {
            target
        };
        if target == reference {
            return true;
        }
    }
    false
}

fn select_push_remotes(config: &RemoteConfig, remotes: &[String], branch: &str) -> Vec<String> {
    let mut ordered = remotes.to_vec();
    ordered.sort_by_key(|remote| remote != "origin");
    let own: Vec<String> = ordered
        .iter()
        .filter(|remote| {
            *remote == "origin"
                || config.values(remote, "push").is_empty()
                || sends_branch_to_itself(config.values(remote, "push"), branch)
        })
        .cloned()
        .collect();
    let candidates = if own.is_empty() { ordered } else { own };
    let mut selected = Vec::new();
    let mut seen: Vec<Vec<String>> = Vec::new();
    for remote in candidates {
        let pushurl = config.values(&remote, "pushurl");
        let url = config.values(&remote, "url");
        let target = if !pushurl.is_empty() {
            pushurl.to_vec()
        } else if !url.is_empty() {
            url.to_vec()
        } else {
            vec![remote.clone()]
        };
        if !seen.contains(&target) {
            seen.push(target);
            selected.push(remote);
        }
    }
    selected
}

fn is_git_true(value: &str) -> bool {
    let lowered = value.trim().to_ascii_lowercase();
    if matches!(lowered.as_str(), "false" | "no" | "off") {
        return false;
    }
    if matches!(lowered.as_str(), "" | "true" | "yes" | "on") {
        return true;
    }
    lowered
        .parse::<i64>()
        .map(|number| number != 0)
        .unwrap_or(false)
}

fn mirror_override(config: &RemoteConfig, remote: &str) -> Vec<String> {
    let values = config.values(remote, "mirror");
    if values.last().is_some_and(|value| is_git_true(value)) {
        vec!["-c".to_owned(), format!("remote.{remote}.mirror=false")]
    } else {
        Vec::new()
    }
}

pub(super) fn current_branch(repo_path: &Path, verbose: bool) -> Option<String> {
    let result = process::read_git(repo_path, &["symbolic-ref", "--quiet", "HEAD"], verbose);
    if !result.success() {
        return None;
    }
    let value = result.stdout.trim();
    if value.is_empty() {
        return None;
    }
    Some(
        value
            .strip_prefix("refs/heads/")
            .unwrap_or(value)
            .to_owned(),
    )
}

fn config_get(repo_path: &Path, key: &str, verbose: bool) -> Result<String, ()> {
    let result = process::read_git(repo_path, &["config", "--get", key], verbose);
    if result.success() {
        return Ok(result.stdout.trim().to_owned());
    }
    if result.code == 1 {
        return Ok(String::new());
    }
    Err(())
}

fn config_value(repo_path: &Path, key: &str, verbose: bool) -> String {
    config_get(repo_path, key, verbose).unwrap_or_default()
}

fn branch_has_upstream(repo_path: &Path, branch: &str, verbose: bool) -> bool {
    let remote = config_value(repo_path, &format!("branch.{branch}.remote"), verbose);
    let merge_ref = config_value(repo_path, &format!("branch.{branch}.merge"), verbose);
    if remote.is_empty() || remote == "." || merge_ref.is_empty() {
        return false;
    }
    let Some(remote_branch) = merge_ref.strip_prefix("refs/heads/") else {
        return false;
    };
    let result = process::read_git(
        repo_path,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{remote}/{remote_branch}"),
        ],
        verbose,
    );
    result.success() && !result.stdout.trim().is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpstreamState {
    Detached,
    NoUpstream,
    TrackingRefMissing,
    Resolved { ahead: usize, behind: usize },
    Unreadable,
}

#[derive(Debug, Clone)]
pub(super) struct BranchUpstream {
    pub state: UpstreamState,
    pub detail: String,
}

impl BranchUpstream {
    fn new(state: UpstreamState, detail: String) -> Self {
        Self { state, detail }
    }

    pub(super) fn is_unreadable(&self) -> bool {
        self.state == UpstreamState::Unreadable
    }

    pub(super) fn publication_push_pending(&self) -> bool {
        match self.state {
            UpstreamState::Unreadable => false,
            UpstreamState::TrackingRefMissing => true,
            UpstreamState::NoUpstream => true,
            UpstreamState::Resolved { ahead, .. } => ahead > 0,
            UpstreamState::Detached => false,
        }
    }
}

fn resolve_upstream_ref(repo_path: &Path, branch: &str, verbose: bool) -> (Option<String>, String) {
    let spec = format!("{branch}@{{u}}");
    let result = process::read_git(
        repo_path,
        &["rev-parse", "--symbolic-full-name", &spec],
        verbose,
    );
    if result.success() {
        let reference = result.stdout.trim();
        if !reference.is_empty() {
            return (Some(reference.to_owned()), String::new());
        }
    }
    let detail = result
        .stderr
        .lines()
        .chain(result.stdout.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("git cannot name the upstream branch")
        .to_owned();
    (None, detail)
}

fn mapped_upstream_ref(repo_path: &Path, branch: &str, verbose: bool) -> Option<Option<String>> {
    let reference = format!("refs/heads/{branch}");
    let result = process::read_git(
        repo_path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(upstream)",
            &reference,
        ],
        verbose,
    );
    if !result.success() {
        return None;
    }
    for line in result.stdout.lines() {
        let (refname, upstream) = line.split_once('\t').unwrap_or((line, ""));
        if refname == reference {
            return Some(Some(upstream.trim().to_owned()));
        }
    }
    None
}

fn tracking_counts(repo_path: &Path, tracking_ref: &str, verbose: bool) -> Option<(usize, usize)> {
    let range = format!("{tracking_ref}...HEAD");
    let result = process::read_git(
        repo_path,
        &["rev-list", "--left-right", "--count", &range],
        verbose,
    );
    if !result.success() {
        return None;
    }
    let mut parts = result.stdout.split_whitespace();
    let behind = parts.next()?.parse::<usize>().ok()?;
    let ahead = parts.next()?.parse::<usize>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((behind, ahead))
}

fn ref_store_holds_unresolvable_ref(repo_path: &Path, reference: &str, verbose: bool) -> bool {
    let verify = process::read_git(
        repo_path,
        &["show-ref", "--verify", "--quiet", reference],
        verbose,
    );
    if verify.code != 1 {
        return true;
    }
    let path_result =
        process::read_git(repo_path, &["rev-parse", "--git-path", reference], verbose);
    if !path_result.success() {
        return true;
    }
    let raw = path_result.stdout.trim();
    if raw.is_empty() {
        return true;
    }
    let path = super::super::gitcmd::resolve_git_path(repo_path, raw);
    match std::fs::symlink_metadata(&path) {
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            false
        }
        Err(_) => true,
        Ok(metadata) => !metadata.is_dir(),
    }
}

pub(super) fn inspect_upstream(repo_path: &Path, branch: &str, verbose: bool) -> BranchUpstream {
    if branch.is_empty() {
        return BranchUpstream::new(UpstreamState::Detached, "detached HEAD".to_owned());
    }
    let remote = match config_get(repo_path, &format!("branch.{branch}.remote"), verbose) {
        Ok(value) => value,
        Err(()) => {
            return BranchUpstream::new(
                UpstreamState::Unreadable,
                "the branch tracking configuration is unreadable".to_owned(),
            );
        }
    };
    let merge = match config_get(repo_path, &format!("branch.{branch}.merge"), verbose) {
        Ok(value) => value,
        Err(()) => {
            return BranchUpstream::new(
                UpstreamState::Unreadable,
                "the branch tracking configuration is unreadable".to_owned(),
            );
        }
    };
    if remote.is_empty() && merge.is_empty() {
        return BranchUpstream::new(UpstreamState::NoUpstream, String::new());
    }
    if remote.is_empty() || merge.is_empty() {
        return BranchUpstream::new(
            UpstreamState::TrackingRefMissing,
            "the branch tracking configuration is incomplete".to_owned(),
        );
    }
    let (tracking_ref, detail) = resolve_upstream_ref(repo_path, branch, verbose);
    if let Some(tracking_ref) = tracking_ref {
        return match tracking_counts(repo_path, &tracking_ref, verbose) {
            Some((behind, ahead)) => {
                BranchUpstream::new(UpstreamState::Resolved { ahead, behind }, String::new())
            }
            None => BranchUpstream::new(
                UpstreamState::Unreadable,
                format!("cannot compare {tracking_ref} with HEAD"),
            ),
        };
    }
    let Some(Some(mapped)) = mapped_upstream_ref(repo_path, branch, verbose) else {
        return BranchUpstream::new(UpstreamState::Unreadable, detail);
    };
    if mapped.is_empty() {
        return BranchUpstream::new(UpstreamState::TrackingRefMissing, detail);
    }
    if ref_store_holds_unresolvable_ref(repo_path, &mapped, verbose) {
        let reason = format!("the upstream ref {mapped} cannot be read");
        return BranchUpstream::new(UpstreamState::Unreadable, format!("{reason} ({detail})"));
    }
    BranchUpstream::new(UpstreamState::TrackingRefMissing, detail)
}

pub(super) fn readable_upstream_message(
    label: &str,
    branch: &str,
    upstream: &BranchUpstream,
) -> String {
    format!(
        "Cannot establish the push state of {label} branch '{branch}'\nReason: {}\nRefusing to continue: an unreadable upstream is not evidence that nothing is pending.\nRepair the tracking, for example `git branch --set-upstream-to=<remote>/{branch} {branch}`, or push the branch explicitly, then retry.",
        upstream.detail
    )
}

pub(super) struct PushTarget {
    pub remote: String,
    pub branch: String,
    pub args: Vec<String>,
}

impl PushTarget {
    pub(super) fn label(&self) -> String {
        format!("{} -> refs/heads/{}", self.remote, self.branch)
    }
}

pub(super) fn read_remotes(repo_path: &Path, verbose: bool) -> Vec<String> {
    let result = process::read_git(repo_path, &["remote"], verbose);
    if !result.success() {
        return Vec::new();
    }
    result
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn build_push_targets(
    repo_path: &Path,
    label: &str,
    branch: &str,
    verbose: bool,
) -> Result<Vec<PushTarget>, String> {
    let remotes = read_remotes(repo_path, verbose);
    if remotes.is_empty() {
        return Err(format!(
            "Push refused for {label}: no named git remote to publish to; add one with `git remote add origin <url>`"
        ));
    }
    let refspec = format!("HEAD:refs/heads/{branch}");
    let track = !branch_has_upstream(repo_path, branch, verbose);
    let config = read_remote_config(repo_path, verbose);
    let selected = select_push_remotes(&config, &remotes, branch);
    let mut targets = Vec::new();
    for remote in selected {
        let mut args = mirror_override(&config, &remote);
        args.push("push".to_owned());
        if track && targets.is_empty() {
            args.push("--set-upstream".to_owned());
        }
        args.push(remote.clone());
        args.push(refspec.clone());
        targets.push(PushTarget {
            remote,
            branch: branch.to_owned(),
            args,
        });
    }
    if targets.is_empty() {
        return Err(format!(
            "Push refused for {label}: no named git remote to publish to; add one with `git remote add origin <url>`"
        ));
    }
    Ok(targets)
}

pub(super) fn run_push_target(repo_path: &Path, target: &PushTarget, stream: bool) -> Outcome {
    let args: Vec<&str> = target.args.iter().map(String::as_str).collect();
    let ssh = git_process::push_ssh_env(repo_path);
    let envs: Vec<(&str, &str)> = ssh.into_iter().collect();
    git_process::run_str(repo_path, &args, &envs, true, stream, None)
}

/// Whether a failed push output says the remote branch moved on.
pub(super) fn failed_because_remote_moved(outcome: &Outcome) -> bool {
    let combined = outcome.combined().to_ascii_lowercase();
    combined.contains("non-fast-forward")
        || combined.contains("fetch first")
        || combined.contains("[rejected]")
        || combined.contains("updates were rejected")
}

pub(super) fn remote_branch_sha(
    repo_path: &Path,
    remote: &str,
    branch: &str,
) -> Result<Option<String>, String> {
    let reference = format!("refs/heads/{branch}");
    let outcome = git_process::verify_remote(
        repo_path,
        &["ls-remote", "--heads", "--", remote, reference.as_str()],
        VERIFY_TIMEOUT,
    );
    if outcome.timed_out {
        return Err("remote check timed out".to_owned());
    }
    if outcome.code != 0 {
        let detail = outcome
            .stderr
            .lines()
            .chain(outcome.stdout.lines())
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("git ls-remote failed");
        return Err(git_process::redact_url_credentials(detail));
    }
    for line in outcome.stdout.lines() {
        let (sha, name) = line.split_once('\t').unwrap_or((line, ""));
        if name.trim() == reference {
            let sha = sha.trim();
            if !sha.is_empty() {
                return Ok(Some(sha.to_owned()));
            }
        }
    }
    Ok(None)
}

pub(super) fn upstream_for_label(
    repo_path: &Path,
    label: &str,
    branch: &str,
    verbose: bool,
) -> Result<BranchUpstream, String> {
    let upstream = inspect_upstream(repo_path, branch, verbose);
    if upstream.is_unreadable() {
        return Err(readable_upstream_message(label, branch, &upstream));
    }
    Ok(upstream)
}

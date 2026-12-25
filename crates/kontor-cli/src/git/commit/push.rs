//! Push target selection, branch policy and push execution for one repository.

use std::collections::BTreeMap;
use std::path::Path;

use kontor_core::branch::BranchName;

use super::super::checkout::process;
use super::super::config::BranchSettings;
use super::process as git_process;
use super::upstream;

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

fn config_value(repo_path: &Path, key: &str, verbose: bool) -> String {
    let result = process::read_git(repo_path, &["config", "--get", key], verbose);
    if result.success() {
        result.stdout.trim().to_owned()
    } else {
        String::new()
    }
}

fn tracking_ref_exists(repo_path: &Path, branch: &str, verbose: bool) -> bool {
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

pub(super) fn is_protected_branch(branch: &str, base_branch: Option<&str>) -> bool {
    matches!(branch, "main" | "master") || base_branch == Some(branch)
}

fn is_release_branch(branch: &str) -> bool {
    let Some(rest) = branch.strip_prefix("releases/v") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(super) fn validate_publication_branch(
    branch: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Result<(), String> {
    if is_release_branch(branch) {
        return Ok(());
    }
    let name = BranchName::parse(branch).map_err(|refusal| refusal.rule().to_owned())?;
    let types = branch_settings
        .branch_rules
        .as_ref()
        .map(|rules| rules.types.as_slice())
        .or(branch_settings.branch_types.as_deref());
    if let Some(types) = types
        && !types.contains(&name.branch_type())
    {
        return Err(
            "branch_type_unknown: the branch type must be one selected by project.branch.types"
                .to_owned(),
        );
    }
    if let Some(key) = name.key() {
        let expected = branch_settings
            .tracker_project_key
            .as_deref()
            .or(project_key);
        if let Some(expected) = expected {
            let prefix = key
                .as_str()
                .split_once('-')
                .map(|(prefix, _)| prefix)
                .unwrap_or("");
            if prefix != expected {
                return Err(
                    "branch_binding_mismatch: the branch key is not a key of the configured tracker project"
                        .to_owned(),
                );
            }
        }
    }
    Ok(())
}

pub(super) fn branch_policy_hints(
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Vec<String> {
    let project = branch_settings
        .tracker_project_key
        .as_deref()
        .or(project_key)
        .unwrap_or("KEY");
    let types = branch_settings
        .branch_rules
        .as_ref()
        .map(|rules| rules.types.as_slice())
        .or(branch_settings.branch_types.as_deref())
        .unwrap_or(&[]);
    let shown = types
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        format!("Expected: <type>/{project}-<number>-<slug> (types: {shown})"),
        format!(
            "Create it deterministically: kontor git --repo <context> checkout -b --from {project}-<number>"
        ),
        "Hotpatch lines are the only keyless form: releases/v<major>.<minor>.<patch>".to_owned(),
    ]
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

fn read_remotes(repo_path: &Path, verbose: bool) -> Vec<String> {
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
    upstream::require_readable(repo_path, label, branch, verbose)?;
    let refspec = format!("HEAD:refs/heads/{branch}");
    let track = !tracking_ref_exists(repo_path, branch, verbose);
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

pub(super) fn run_push_target(repo_path: &Path, target: &PushTarget) -> git_process::Outcome {
    let args: Vec<&str> = target.args.iter().map(String::as_str).collect();
    git_process::run(repo_path, &args, &[], true)
}

pub(super) fn remote_branch_sha(
    repo_path: &Path,
    remote: &str,
    branch: &str,
) -> Result<Option<String>, String> {
    let reference = format!("refs/heads/{branch}");
    let outcome = git_process::remote_check(
        repo_path,
        &["ls-remote", "--heads", "--", remote, reference.as_str()],
    );
    if outcome.timed_out {
        return Err("remote check timed out".to_owned());
    }
    if outcome.code != 0 {
        return Err("remote check failed".to_owned());
    }
    for line in outcome.output.lines() {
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

/// The remote branch commit when it is not contained in the local commit.
pub(super) fn remote_moved_on(
    repo_path: &Path,
    remote: &str,
    branch: &str,
    local_sha: &str,
) -> Option<String> {
    let remote_sha = remote_branch_sha(repo_path, remote, branch)
        .ok()
        .flatten()?;
    if remote_sha == local_sha {
        return None;
    }
    let object = format!("{remote_sha}^{{commit}}");
    let exists = process::read_git(repo_path, &["cat-file", "-e", &object], false);
    if !exists.success() {
        return Some(remote_sha);
    }
    let ancestor = process::read_git(
        repo_path,
        &["merge-base", "--is-ancestor", &remote_sha, local_sha],
        false,
    );
    if ancestor.code == 1 {
        Some(remote_sha)
    } else {
        None
    }
}

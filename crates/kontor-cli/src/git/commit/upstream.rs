//! Readable-upstream preflight for publication.
//!
//! A broken or inaccessible tracking ref is unknown, not absent, so a push
//! (including a dry run) stops before the commit instead of treating it as
//! nothing pending. A missing ref or no upstream configuration is not refused.

use std::path::Path;

use super::super::checkout::process::{RunResult, read_git};
use super::super::gitcmd;

fn config_value(repo_path: &Path, key: &str, verbose: bool) -> Result<String, ()> {
    let result = read_git(repo_path, &["config", "--get", key], verbose);
    match result.code {
        0 => Ok(result.stdout.trim().to_owned()),
        1 => Ok(String::new()),
        _ => Err(()),
    }
}

fn first_detail_line(result: &RunResult) -> String {
    let text = if result.stderr.trim().is_empty() {
        &result.stdout
    } else {
        &result.stderr
    };
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("git cannot name the upstream branch")
        .to_owned()
}

fn mapped_upstream_ref(repo_path: &Path, branch: &str, verbose: bool) -> Option<String> {
    let wanted = format!("refs/heads/{branch}");
    let result = read_git(
        repo_path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(upstream)",
            wanted.as_str(),
        ],
        verbose,
    );
    if !result.success() {
        return None;
    }
    for line in result.stdout.lines() {
        if let Some((refname, upstream)) = line.split_once('\t')
            && refname == wanted
        {
            return Some(upstream.trim().to_owned());
        }
    }
    None
}

fn ref_store_holds_unresolvable_ref(repo_path: &Path, reference: &str, verbose: bool) -> bool {
    let verify = read_git(
        repo_path,
        &["show-ref", "--verify", "--quiet", reference],
        verbose,
    );
    if verify.code != 1 {
        return true;
    }
    let path_result = read_git(repo_path, &["rev-parse", "--git-path", reference], verbose);
    if !path_result.success() {
        return true;
    }
    let raw = path_result.stdout.trim();
    if raw.is_empty() {
        return true;
    }
    let path = gitcmd::resolve_git_path(repo_path, raw);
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

fn unreadable_detail(repo_path: &Path, branch: &str, verbose: bool) -> Option<String> {
    let remote = match config_value(repo_path, &format!("branch.{branch}.remote"), verbose) {
        Ok(value) => value,
        Err(()) => return Some("the branch tracking configuration is unreadable".to_owned()),
    };
    let merge = match config_value(repo_path, &format!("branch.{branch}.merge"), verbose) {
        Ok(value) => value,
        Err(()) => return Some("the branch tracking configuration is unreadable".to_owned()),
    };
    if remote.is_empty() || merge.is_empty() {
        return None;
    }
    let resolve = read_git(
        repo_path,
        &[
            "rev-parse",
            "--symbolic-full-name",
            &format!("{branch}@{{u}}"),
        ],
        verbose,
    );
    if resolve.success() {
        let tracking_ref = resolve.stdout.trim();
        if !tracking_ref.is_empty() {
            let counts = read_git(
                repo_path,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("{tracking_ref}...HEAD"),
                ],
                verbose,
            );
            if !counts.success() || counts.stdout.split_whitespace().count() != 2 {
                return Some(format!("cannot compare {tracking_ref} with HEAD"));
            }
            return None;
        }
    }
    let detail = first_detail_line(&resolve);
    let Some(mapped_ref) = mapped_upstream_ref(repo_path, branch, verbose) else {
        return Some(detail);
    };
    if mapped_ref.is_empty() {
        return None;
    }
    if ref_store_holds_unresolvable_ref(repo_path, &mapped_ref, verbose) {
        return Some(format!(
            "the upstream ref {mapped_ref} cannot be read ({detail})"
        ));
    }
    None
}

pub(super) fn require_readable(
    repo_path: &Path,
    label: &str,
    branch: &str,
    verbose: bool,
) -> Result<(), String> {
    let Some(detail) = unreadable_detail(repo_path, branch, verbose) else {
        return Ok(());
    };
    Err(format!(
        "Cannot establish the push state of {label} branch '{branch}'\nReason: {detail}\nRefusing to continue: an unreadable upstream is not evidence that nothing is pending, so no PR or transition is started.\nRepair the tracking, for example `git branch --set-upstream-to=<remote>/{branch} {branch}`, or push the branch explicitly, then retry."
    ))
}

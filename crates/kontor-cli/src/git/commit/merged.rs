//! Merged pull-request lookup that covers a branch HEAD, with shallow
//! history completed and every lookup failure failing closed.

use std::path::Path;

use serde_json::Value;

use super::super::checkout::process as runner;
use super::super::gh::{self, GhCall};
use super::process;
use super::report::{error, say, warn};

#[derive(Debug, Clone)]
pub(super) struct MergedPr {
    pub url: String,
    pub number: Option<u64>,
    pub head_oid: String,
}

pub(super) enum LookupError {
    Interrupted,
    TimedOut,
    Failure(String),
}

fn safe(value: &str) -> String {
    gh::safe_text(value)
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(gh::safe_text)
        .unwrap_or_default()
}

fn list_merged_pars(rows: &Value) -> Result<Vec<MergedPr>, String> {
    let Some(rows) = rows.as_array() else {
        return Err("gh pr list --state merged did not return a JSON list".to_owned());
    };
    let mut merged = Vec::new();
    for raw in rows {
        let Some(object) = raw.as_object() else {
            return Err("gh pr list --state merged returned a non-object row".to_owned());
        };
        let url = object.get("url").and_then(Value::as_str).unwrap_or("");
        let head_oid = object
            .get("headRefOid")
            .and_then(Value::as_str)
            .unwrap_or("");
        if url.is_empty() || head_oid.is_empty() {
            return Err(
                "gh pr list --state merged returned a row without url/headRefOid".to_owned(),
            );
        }
        let number = object.get("number").and_then(Value::as_u64);
        merged.push(MergedPr {
            url: url.to_owned(),
            number,
            head_oid: head_oid.to_owned(),
        });
    }
    Ok(merged)
}

fn list_merged_prs(
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
) -> Result<Vec<MergedPr>, LookupError> {
    let arguments: Vec<String> = [
        "pr",
        "list",
        "--repo",
        repo_slug,
        "--head",
        source_branch,
        "--base",
        destination_branch,
        "--state",
        "merged",
        "--json",
        "url,number,headRefOid",
        "--limit",
        "100",
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect();
    match gh::call_gh(&arguments, gh::GH_TIMEOUT, false) {
        GhCall::Missing => Err(LookupError::Failure(
            "GitHub CLI not found in PATH".to_owned(),
        )),
        GhCall::Interrupted => Err(LookupError::Interrupted),
        GhCall::Output(output) => {
            if output.interrupted {
                return Err(LookupError::Interrupted);
            }
            if output.timed_out {
                return Err(LookupError::TimedOut);
            }
            if output.code != 0 {
                let detail = output.detail();
                let suffix = if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                };
                return Err(LookupError::Failure(format!(
                    "gh pr list --state merged exited {}{suffix}",
                    output.code
                )));
            }
            let payload: Value = serde_json::from_str(&output.stdout).map_err(|_| {
                LookupError::Failure(
                    "gh pr list --state merged returned unreadable JSON".to_owned(),
                )
            })?;
            list_merged_pars(&payload).map_err(LookupError::Failure)
        }
    }
}

fn read_git_checked(repo_path: &Path, args: &[&str]) -> Result<runner::RunResult, LookupError> {
    let result = runner::read_git(repo_path, args, false);
    if result.interrupted || runner::interrupted() {
        return Err(LookupError::Interrupted);
    }
    Ok(result)
}

fn local_head(repo_path: &Path) -> Result<String, LookupError> {
    let result = read_git_checked(repo_path, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    let head = result.stdout.trim();
    if !result.success() || head.is_empty() {
        return Err(LookupError::Failure(format!(
            "Cannot read local HEAD for {}",
            repo_path.display()
        )));
    }
    Ok(head.to_owned())
}

fn has_commit(repo_path: &Path, oid: &str) -> Result<bool, LookupError> {
    let object = format!("{oid}^{{commit}}");
    let result = read_git_checked(repo_path, &["cat-file", "-e", &object])?;
    Ok(result.success())
}

fn is_ancestor(repo_path: &Path, ancestor: &str, descendant: &str) -> Result<bool, LookupError> {
    let result = read_git_checked(
        repo_path,
        &["merge-base", "--is-ancestor", ancestor, descendant],
    )?;
    if result.code == 0 {
        return Ok(true);
    }
    if result.code == 1 {
        return Ok(false);
    }
    let detail = first_line(if result.stderr.trim().is_empty() {
        &result.stdout
    } else {
        &result.stderr
    });
    let suffix = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    Err(LookupError::Failure(format!(
        "cannot compare {} with {}{suffix}",
        safe(ancestor),
        safe(descendant)
    )))
}

fn is_shallow_repository(repo_path: &Path) -> Result<bool, LookupError> {
    let result = read_git_checked(repo_path, &["rev-parse", "--is-shallow-repository"])?;
    if !result.success() {
        let detail = first_line(if result.stderr.trim().is_empty() {
            &result.stdout
        } else {
            &result.stderr
        });
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        return Err(LookupError::Failure(format!(
            "cannot read whether the repository is shallow{suffix}"
        )));
    }
    Ok(result.stdout.trim() == "true")
}

fn shallow_dry_run_failure(merged: &MergedPr, branch: &str) -> String {
    format!(
        "the repository history is shallow, so the merged-PR decision for merged head {} of {} needs a non-dry run, which will deepen the history for branch '{branch}'",
        safe(&merged.head_oid),
        gh::safe_text(&merged.url)
    )
}

fn fetch_outcome(output: &process::Outcome) -> String {
    let detail = first_line(&output.output);
    if detail.is_empty() {
        format!("exit {}", output.code)
    } else {
        detail
    }
}

fn fetch_refs(merged: &MergedPr) -> Vec<String> {
    let mut refs = Vec::new();
    if let Some(number) = merged.number {
        refs.push(format!("refs/pull/{number}/head"));
    }
    refs.push(merged.head_oid.clone());
    refs
}

fn run_fetch(
    repo_path: &Path,
    unshallow: bool,
    reference: &str,
) -> Result<process::Outcome, LookupError> {
    let mut args = vec!["fetch", "--quiet"];
    if unshallow {
        args.push("--unshallow");
    }
    args.extend(["--no-tags", "--no-write-fetch-head", "origin", reference]);
    let output = process::network_fetch(repo_path, &args);
    if output.interrupted || runner::interrupted() {
        return Err(LookupError::Interrupted);
    }
    if output.timed_out {
        return Err(LookupError::TimedOut);
    }
    Ok(output)
}

fn fetch_absent(
    repo_path: &Path,
    merged: &MergedPr,
    branch: &str,
    dry_run: bool,
) -> Result<(), LookupError> {
    if dry_run {
        if is_shallow_repository(repo_path)? {
            return Err(LookupError::Failure(shallow_dry_run_failure(
                merged, branch,
            )));
        }
        return Err(LookupError::Failure(format!(
            "cannot establish merged head {} for {}: not present locally in a dry run",
            safe(&merged.head_oid),
            gh::safe_text(&merged.url)
        )));
    }
    fetch_merged_head(repo_path, merged)
}

fn fetch_merged_head(repo_path: &Path, merged: &MergedPr) -> Result<(), LookupError> {
    let refs = fetch_refs(merged);
    let mut detail = String::new();
    for reference in refs {
        let output = run_fetch(repo_path, false, &reference)?;
        if output.success() {
            detail.clear();
            if has_commit(repo_path, &merged.head_oid)? {
                return Ok(());
            }
            continue;
        }
        detail = fetch_outcome(&output);
    }
    let suffix = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    Err(LookupError::Failure(format!(
        "cannot establish merged head {} for {}{suffix}",
        safe(&merged.head_oid),
        gh::safe_text(&merged.url)
    )))
}

fn deepen_merged_head_history(
    repo_path: &Path,
    merged: &MergedPr,
    branch: &str,
) -> Result<(), LookupError> {
    say(format!(
        "Shallow clone: deepening history for branch '{}' to resolve merged head {} of {}",
        gh::safe_text(branch),
        safe(&merged.head_oid),
        gh::safe_text(&merged.url)
    ));
    let refs = fetch_refs(merged);
    let mut detail = String::new();
    for reference in refs {
        let output = run_fetch(repo_path, true, &reference)?;
        if output.success() {
            if !is_shallow_repository(repo_path)? {
                return Ok(());
            }
            detail = "the repository history is still shallow".to_owned();
            continue;
        }
        detail = fetch_outcome(&output);
    }
    let suffix = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    Err(LookupError::Failure(format!(
        "cannot complete the shallow history for merged head {} of {}{suffix}",
        safe(&merged.head_oid),
        gh::safe_text(&merged.url)
    )))
}

fn merged_head_covers_local_head(
    repo_path: &Path,
    local_head: &str,
    merged: &MergedPr,
    branch: &str,
    dry_run: bool,
) -> Result<bool, LookupError> {
    if is_ancestor(repo_path, local_head, &merged.head_oid)? {
        return Ok(true);
    }
    if !is_shallow_repository(repo_path)? {
        return Ok(false);
    }
    if dry_run {
        return Err(LookupError::Failure(shallow_dry_run_failure(
            merged, branch,
        )));
    }
    deepen_merged_head_history(repo_path, merged, branch)?;
    if is_ancestor(repo_path, local_head, &merged.head_oid)? {
        return Ok(true);
    }
    if is_shallow_repository(repo_path)? {
        return Err(LookupError::Failure(format!(
            "cannot prove {local_head} is not an ancestor of {}: the repository history is still shallow",
            safe(&merged.head_oid)
        )));
    }
    Ok(false)
}

pub(super) fn find_merged_pr_covering_head(
    repo_path: &Path,
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
    dry_run: bool,
) -> Result<Option<MergedPr>, LookupError> {
    let merged_prs = list_merged_prs(repo_slug, source_branch, destination_branch)?;
    let local = local_head(repo_path)?;
    let mut unresolved = String::new();
    for merged in merged_prs {
        if merged.head_oid == local {
            return Ok(Some(merged));
        }
        if !has_commit(repo_path, &merged.head_oid)? {
            match fetch_absent(repo_path, &merged, source_branch, dry_run) {
                Ok(()) => {}
                Err(LookupError::Interrupted) => return Err(LookupError::Interrupted),
                Err(LookupError::TimedOut) => return Err(LookupError::TimedOut),
                Err(LookupError::Failure(failure)) => {
                    unresolved = failure;
                    continue;
                }
            }
        }
        match merged_head_covers_local_head(repo_path, &local, &merged, source_branch, dry_run) {
            Ok(true) => return Ok(Some(merged)),
            Ok(false) => {}
            Err(LookupError::Interrupted) => return Err(LookupError::Interrupted),
            Err(LookupError::TimedOut) => return Err(LookupError::TimedOut),
            Err(LookupError::Failure(failure)) => unresolved = failure,
        }
    }
    if unresolved.is_empty() {
        Ok(None)
    } else {
        Err(LookupError::Failure(unresolved))
    }
}

pub(super) fn report_merged_pr(merged: &MergedPr, branch: &str, pushed: bool, dry_run: bool) {
    let branch = gh::safe_text(branch);
    warn(format!(
        "GitHub PR already merged: {}",
        gh::safe_text(&merged.url)
    ));
    if dry_run {
        say(format!(
            "[dry-run] would not create a GitHub PR: '{branch}' HEAD is already in a merged PR"
        ));
        return;
    }
    if pushed {
        say(format!("The push re-created the remote branch '{branch}'"));
        say(format!(
            "Delete it if it is no longer needed: git push origin --delete {branch}"
        ));
        return;
    }
    say(format!(
        "No push ran; delete the remote branch if it exists: git push origin --delete {branch}"
    ));
}

/// The exit class for a run that opened no PR because the work is merged.
pub(super) fn merged_stop_code(merged: &[MergedPr], transition_query: Option<&str>) -> u8 {
    let urls = merged
        .iter()
        .map(|item| gh::safe_text(&item.url))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(query) = transition_query.filter(|query| !query.is_empty()) {
        error(format!(
            "Jira transition '{query}' not applied: the branch HEAD is already merged in {urls}"
        ));
        say("No pull request was opened for already-merged work");
        1
    } else {
        0
    }
}

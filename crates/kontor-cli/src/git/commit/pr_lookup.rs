//! Existing pull-request lookup and a recovery read after a lost answer.

use std::path::Path;

use serde_json::Value;

use super::super::checkout::process as runner;
use super::super::gh::{self, GH_RECOVERY_TIMEOUT, GH_TIMEOUT, GhCall};

pub(super) struct ExistingPr {
    pub url: String,
    pub title: String,
    pub number: Option<u64>,
}

pub(super) enum ExistingLookup {
    Found(ExistingPr),
    None,
    Interrupted,
    TimedOut,
}

pub(super) enum RecoveredState {
    Open(String),
    Merged(String),
    Unknown,
}

fn parse_existing(stdout: &str) -> Option<ExistingPr> {
    let payload: Value = serde_json::from_str(stdout).ok()?;
    let rows = payload.as_array()?;
    let first = rows.first()?.as_object()?;
    let url = first.get("url").and_then(Value::as_str)?;
    if url.is_empty() {
        return None;
    }
    let title = first
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let number = first.get("number").and_then(Value::as_u64);
    Some(ExistingPr {
        url: url.to_owned(),
        title,
        number,
    })
}

fn open_list_arguments(
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
) -> Vec<String> {
    [
        "pr",
        "list",
        "--repo",
        repo_slug,
        "--head",
        source_branch,
        "--base",
        destination_branch,
        "--state",
        "open",
        "--json",
        "url,title,number",
        "--limit",
        "1",
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect()
}

pub(super) fn merged_list_arguments(
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
) -> Vec<String> {
    [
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
    .collect()
}

pub(super) fn find_existing_pr(
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
    recover: bool,
) -> ExistingLookup {
    if gh::find_gh().is_none() {
        return ExistingLookup::None;
    }
    let arguments = open_list_arguments(repo_slug, source_branch, destination_branch);
    let timeout = if recover {
        GH_RECOVERY_TIMEOUT
    } else {
        GH_TIMEOUT
    };
    match gh::call_gh(&arguments, timeout, recover) {
        GhCall::Missing => ExistingLookup::None,
        GhCall::Interrupted => ExistingLookup::Interrupted,
        GhCall::Output(output) => {
            if output.interrupted {
                return ExistingLookup::Interrupted;
            }
            if output.timed_out {
                return ExistingLookup::TimedOut;
            }
            if output.code != 0 {
                return ExistingLookup::None;
            }
            match parse_existing(&output.stdout) {
                Some(existing) => ExistingLookup::Found(existing),
                None => ExistingLookup::None,
            }
        }
    }
}

fn recover_local_head(repo_path: &Path) -> Option<String> {
    let result = runner::recover_read_git(
        repo_path,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        GH_RECOVERY_TIMEOUT,
    );
    if !result.success() {
        return None;
    }
    let head = result.stdout.trim();
    (!head.is_empty()).then(|| head.to_owned())
}

fn recover_merged_url(
    repo_path: &Path,
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
) -> Option<String> {
    let arguments = merged_list_arguments(repo_slug, source_branch, destination_branch);
    let GhCall::Output(output) = gh::call_gh(&arguments, GH_RECOVERY_TIMEOUT, true) else {
        return None;
    };
    if output.code != 0 || output.timed_out {
        return None;
    }
    let payload: Value = serde_json::from_str(&output.stdout).ok()?;
    let rows = payload.as_array()?;
    let local = recover_local_head(repo_path);
    for row in rows {
        let Some(object) = row.as_object() else {
            continue;
        };
        let Some(url) = object.get("url").and_then(Value::as_str) else {
            continue;
        };
        let Some(head_oid) = object.get("headRefOid").and_then(Value::as_str) else {
            continue;
        };
        if local.as_deref() == Some(head_oid) {
            return Some(url.to_owned());
        }
        if let Some(local) = local.as_deref() {
            let result = runner::recover_read_git(
                repo_path,
                &["merge-base", "--is-ancestor", local, head_oid],
                GH_RECOVERY_TIMEOUT,
            );
            if result.code == 0 {
                return Some(url.to_owned());
            }
        }
    }
    None
}

/// Re-read the true PR state after a create answer was lost; never retries the
/// create request itself.
pub(super) fn recover_state(
    repo_path: &Path,
    repo_slug: &str,
    source_branch: &str,
    destination_branch: &str,
) -> RecoveredState {
    if let ExistingLookup::Found(existing) =
        find_existing_pr(repo_slug, source_branch, destination_branch, true)
    {
        return RecoveredState::Open(existing.url);
    }
    if let Some(url) = recover_merged_url(repo_path, repo_slug, source_branch, destination_branch) {
        return RecoveredState::Merged(url);
    }
    RecoveredState::Unknown
}

/// A recovery read of one PR by number or branch after a merge answer was lost.
pub(super) fn recover_pr_state(repo_slug: &str, selector: &str) -> Option<(String, String)> {
    gh::find_gh()?;
    let arguments: Vec<String> = [
        "pr",
        "view",
        selector,
        "--repo",
        repo_slug,
        "--json",
        "state,url",
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect();
    let GhCall::Output(output) = gh::call_gh(&arguments, GH_RECOVERY_TIMEOUT, true) else {
        return None;
    };
    if output.timed_out || output.code != 0 {
        return None;
    }
    let payload: Value = serde_json::from_str(&output.stdout).ok()?;
    let object = payload.as_object()?;
    let state = object.get("state").and_then(Value::as_str).unwrap_or("");
    let url = object.get("url").and_then(Value::as_str).unwrap_or("");
    if state.is_empty() || url.is_empty() {
        return None;
    }
    Some((state.to_owned(), url.to_owned()))
}

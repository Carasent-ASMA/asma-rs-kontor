//! Direct Jira lookup for branch creation and completion, using the shared
//! client setup in `crate::jira::client`.

use std::ffi::OsStr;

use clap_complete::engine::CompletionCandidate;
use kontor_jira::{JiraReadError, JiraReadFailure};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::jira::client::{
    ClientSettings, build_client, build_search_jql, build_search_query, convert_issue,
    filter_issues, looks_like_issue_key, normalize_issue_key, tracker_project_key,
};
pub(crate) use crate::jira::client::{JiraIssue, safe_text};
use crate::jira::config::TrackerSettings;

use crate::output::ExitClass;

use super::checkout::process::{error, say};
use super::checkout::selection;
use super::config::{self, BranchSettings};

fn tracker(settings: &BranchSettings) -> TrackerSettings {
    TrackerSettings {
        site: settings.tracker_site.clone(),
        project_key: settings.tracker_project_key.clone(),
    }
}

pub(crate) fn tracker_project_key_for_branch(settings: &BranchSettings) -> Result<String, String> {
    tracker_project_key(&tracker(settings))
}

fn describe_failure(err: &JiraReadError, search: bool) -> (String, String) {
    let request_detail = if search {
        "Jira rejected the search request"
    } else {
        "Jira rejected request"
    };
    match err.failure {
        JiraReadFailure::Permission => (
            format!("http {}", err.status.unwrap_or(403)),
            request_detail.to_owned(),
        ),
        JiraReadFailure::NotFound => ("http 404".to_owned(), request_detail.to_owned()),
        JiraReadFailure::Rejected => (
            format!("http {}", err.status.unwrap_or(400)),
            err.detail().to_owned(),
        ),
        JiraReadFailure::RateLimited => (
            format!("http {}", err.status.unwrap_or(503)),
            err.detail().to_owned(),
        ),
        JiraReadFailure::Timeout => (
            "timeout".to_owned(),
            if search {
                "Jira search timed out".to_owned()
            } else {
                "Jira request timed out".to_owned()
            },
        ),
        JiraReadFailure::Transport => ("network error".to_owned(), err.detail().to_owned()),
        JiraReadFailure::Oversized | JiraReadFailure::Malformed => {
            ("invalid response".to_owned(), err.detail().to_owned())
        }
        JiraReadFailure::Bounded => ("search too broad".to_owned(), err.detail().to_owned()),
        JiraReadFailure::Credential => (
            "missing authentication".to_owned(),
            "Set JIRA_EMAIL and JIRA_API_TOKEN".to_owned(),
        ),
        JiraReadFailure::Configuration => {
            ("missing configuration".to_owned(), err.detail().to_owned())
        }
    }
}

fn report_failure(err: &JiraReadError, search: bool) {
    let (reason, details) = describe_failure(err, search);
    error("Jira integration failed while creating branch");
    say(format!("Reason: {reason}"));
    say(format!("Details: {details}"));
    say("Check Jira connectivity and credentials, then retry.");
}

fn report_not_found(search: bool) {
    error("Jira integration failed while creating branch");
    say("Reason: http 404");
    say(format!(
        "Details: {}",
        if search {
            "Jira rejected the search request"
        } else {
            "Jira rejected request"
        }
    ));
    say("Check Jira connectivity and credentials, then retry.");
}

/// Resolve `--from` to one issue, either manually or through Jira.
pub(crate) fn resolve_issue(
    settings: &BranchSettings,
    source: &str,
    branch_type: &str,
    title: Option<&str>,
    manual: bool,
) -> Result<JiraIssue, ExitClass> {
    let normalized = normalize_issue_key(source);
    let tracker = tracker(settings);
    if manual {
        if let Err(problem) = tracker_project_key(&tracker) {
            error(problem);
            return Err(ExitClass::Unexpected);
        }
        if branch_type == "auto" {
            error(
                "--manual requires explicit --type (feat|fix|docs|chore|refactor|test|perf|build|ci|releases)",
            );
            return Err(ExitClass::Unexpected);
        }
        let Some(title) = title.map(str::trim).filter(|value| !value.is_empty()) else {
            error("--manual requires --title");
            return Err(ExitClass::Unexpected);
        };
        return Ok(JiraIssue {
            key: normalized,
            summary: title.to_owned(),
            issue_type: "manual".to_owned(),
            read: None,
        });
    }

    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            error(problem);
            return Err(ExitClass::Unexpected);
        }
    };

    if looks_like_issue_key(&normalized) {
        let outcome = match run_future(run_future_interruptible(client.issue(&normalized))) {
            Ok(result) => result,
            Err(Interrupted) => {
                error("Branch creation interrupted");
                return Err(ExitClass::Code(130));
            }
        };
        return match outcome {
            Ok(answer) => match answer.issue {
                Some(issue) => Ok(convert_issue(issue)),
                None => {
                    report_not_found(false);
                    Err(ExitClass::Unexpected)
                }
            },
            Err(failure) => {
                report_failure(&failure, false);
                Err(ExitClass::Unexpected)
            }
        };
    }

    let project_key = client.project_key().to_owned();
    let query = build_search_query(&normalized, &project_key);
    let jql = build_search_jql(&project_key, &query);
    let outcome = match run_future(run_future_interruptible(client.search_page(&jql, None))) {
        Ok(result) => result,
        Err(Interrupted) => {
            error("Branch creation interrupted");
            return Err(ExitClass::Code(130));
        }
    };
    let issues = match outcome {
        Ok(page) => filter_issues(page.issues, &project_key, &query),
        Err(failure) => {
            report_failure(&failure, true);
            return Err(ExitClass::Unexpected);
        }
    };
    let shown_query = safe_text(&normalized);
    if issues.len() == 1 {
        let issue = issues.into_iter().next().expect("one issue");
        say(format!("Resolved --from '{shown_query}' -> {}", issue.key));
        return Ok(issue);
    }
    if issues.is_empty() {
        error(format!("No Jira issues matched --from '{shown_query}'"));
        say(format!(
            "Try a more specific term or key prefix (examples: {project_key}-3, modules)"
        ));
        return Err(ExitClass::Unexpected);
    }
    error(format!(
        "Multiple Jira issues matched --from '{shown_query}'"
    ));
    for issue in issues.iter().take(10) {
        say(format!("- {} · {}", issue.key, issue.summary));
    }
    Err(ExitClass::Unexpected)
}

/// Completion lookup for branch creation: shared silent single-attempt lookup.
pub(crate) fn completion_issues(
    settings: &BranchSettings,
    current: &str,
) -> Option<Vec<JiraIssue>> {
    crate::jira::client::completion_issues(&tracker(settings), current)
}

/// `--from` / `worktree add` argument completion: matching Jira issues, with
/// `type: summary` help text. Missing inputs and Jira failures stay silent.
pub(crate) fn issue_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let context = selection::completion_context();
    let Ok((_, settings)) = config::load_branch(context.config_dir.as_deref()) else {
        return Vec::new();
    };
    let secret_set = crate::jira::config::read_project(context.config_dir.as_deref())
        .map(|project| crate::screen::SecretSet::for_project(&project))
        .unwrap_or_default();
    let Some(issues) = completion_issues(&settings, current) else {
        return Vec::new();
    };
    issues
        .into_iter()
        .map(|issue| {
            let summary = secret_set.line(&safe_text(&issue.summary));
            let summary: String = summary.chars().take(80).collect();
            let help = format!(
                "{}: {}",
                secret_set.line(&safe_text(&issue.issue_type)),
                summary
            );
            CompletionCandidate::new(issue.key)
                .help(Some(secret_set.line(&safe_text(&help)).into()))
        })
        .collect()
}

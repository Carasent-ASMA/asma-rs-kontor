//! Direct read-only Jira lookup for branch creation and completion.
//!
//! The tracker site and project key come only from the selected project's
//! `project.tracker` block; the person's credentials come only from
//! `JIRA_EMAIL` and `JIRA_API_TOKEN`. Values are never printed, passed to Git
//! or written to any file.

use std::time::Duration;

use kontor_core::branch::TrackerKey;
use kontor_jira::{
    JiraReadError, JiraReadFailure, JiraReadIssue, JiraReadLimits, JiraReadOnly, JiraRetryPolicy,
};

use crate::output::ExitClass;

use super::super::checkout::process::{error, say};
use super::super::config::{BranchSettings, TrackerSettings};
use super::{Interrupted, run_future, run_future_interruptible};

const COMMAND_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const COMMAND_ATTEMPTS: u32 = 2;
const COMPLETION_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const COMPLETION_CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const SEARCH_PAGE_SIZE: u32 = 30;

#[derive(Debug, Clone)]
pub(crate) struct JiraIssue {
    pub key: String,
    pub summary: String,
    pub issue_type: String,
    /// The complete read answer, kept so a branch hook never reads the issue again.
    pub read: Option<JiraReadIssue>,
}

/// Strip terminal/control characters from text that came from Jira (or a
/// person's argument before it is printed). A control character becomes a
/// space so words on either side stay separate, matching the slug the present
/// command derives from the same raw summary.
pub(crate) fn sanitize(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn normalize_issue_key(raw: &str) -> String {
    raw.trim().to_uppercase()
}

fn looks_like_issue_key(value: &str) -> bool {
    let Some((project, number)) = value.split_once('-') else {
        return false;
    };
    let bytes = project.as_bytes();
    if bytes.len() < 2
        || !bytes[0].is_ascii_uppercase()
        || !bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        return false;
    }
    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn valid_project_key(project_key: &str) -> bool {
    let candidate = format!("{project_key}-1");
    TrackerKey::parse(&candidate)
        .map(|key| {
            key.as_str()
                .split_once('-')
                .is_some_and(|(project, _)| project == project_key)
        })
        .unwrap_or(false)
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn tracker_project_key(settings: &TrackerSettings) -> Result<String, String> {
    let Some(project_key) = settings
        .tracker_project_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Err("project.tracker.project_key is missing".to_owned());
    };
    if !valid_project_key(project_key) {
        return Err("invalid project.tracker.project_key".to_owned());
    }
    Ok(project_key.to_owned())
}

struct ClientSettings {
    attempts: u32,
    connect_timeout: Duration,
    request_timeout: Duration,
}

fn build_client(
    settings: &TrackerSettings,
    limits: ClientSettings,
) -> Result<JiraReadOnly, String> {
    let project_key = tracker_project_key(settings)?;
    let site = settings
        .tracker_site
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "project.tracker.site is missing".to_owned())?;
    let email = env_nonempty("JIRA_EMAIL").ok_or_else(|| "JIRA_EMAIL is not set".to_owned())?;
    let token =
        env_nonempty("JIRA_API_TOKEN").ok_or_else(|| "JIRA_API_TOKEN is not set".to_owned())?;
    let read_limits = JiraReadLimits {
        connect_timeout: limits.connect_timeout,
        request_timeout: limits.request_timeout,
        page_size: SEARCH_PAGE_SIZE,
        ..JiraReadLimits::default()
    };
    let retry = JiraRetryPolicy {
        max_attempts: limits.attempts,
        base_delay: Duration::from_millis(200),
        max_delay: Duration::from_secs(1),
        max_retry_after: Duration::from_secs(2),
    };
    JiraReadOnly::with_credentials(
        site,
        project_key.clone(),
        format!("project = {project_key}"),
        email,
        token,
        read_limits,
        retry,
    )
    .map_err(|failure| {
        if failure.failure == JiraReadFailure::Configuration {
            format!("project.tracker.site is invalid: {}", failure.detail())
        } else if failure.failure == JiraReadFailure::Credential {
            "JIRA_EMAIL or JIRA_API_TOKEN is not supported".to_owned()
        } else {
            format!("Jira read configuration failed: {}", failure.detail())
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchMode {
    Recent,
    Key,
    Summary,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchQuery {
    mode: SearchMode,
    term: String,
    tokens: Vec<String>,
}

/// The same newest / key-prefix / word searches the present command sends:
/// trailing `+` characters are stripped for the search term, a project key
/// prefix alone means newest, `KEY-<digits>` searches the key, and anything
/// else is split into alphanumeric summary terms ANDed together.
pub(crate) fn build_search_query(incomplete: &str, project_key: &str) -> SearchQuery {
    let base = incomplete.trim().trim_end_matches('+');
    if base.is_empty() {
        return SearchQuery {
            mode: SearchMode::Recent,
            term: String::new(),
            tokens: Vec::new(),
        };
    }
    let normalized = normalize_issue_key(base);
    let key_prefix = format!("{project_key}-");
    if normalized == key_prefix {
        return SearchQuery {
            mode: SearchMode::Recent,
            term: String::new(),
            tokens: Vec::new(),
        };
    }
    let digits_only = normalized
        .strip_prefix(&key_prefix)
        .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()));
    if digits_only {
        return SearchQuery {
            mode: SearchMode::Key,
            term: normalized,
            tokens: Vec::new(),
        };
    }
    let term = base.trim().to_owned();
    let escaped = term.replace('"', "");
    let tokens = escaped
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    SearchQuery {
        mode: SearchMode::Summary,
        term,
        tokens,
    }
}

pub(crate) fn build_search_jql(project_key: &str, query: &SearchQuery) -> String {
    let escaped = query.term.replace('"', "");
    match query.mode {
        SearchMode::Recent => format!("project = {project_key} ORDER BY created DESC"),
        SearchMode::Key => {
            format!("project = {project_key} AND key ~ \"{escaped}*\" ORDER BY created DESC")
        }
        SearchMode::Summary => {
            if query.tokens.is_empty() {
                format!("project = {project_key} ORDER BY created DESC")
            } else {
                let filters = query
                    .tokens
                    .iter()
                    .map(|token| format!("summary ~ \"{token}*\""))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                format!("project = {project_key} AND {filters} ORDER BY created DESC")
            }
        }
    }
}

fn convert_issue(issue: JiraReadIssue) -> JiraIssue {
    let key = issue.key.clone();
    let summary = sanitize(&issue.summary);
    let issue_type = sanitize(&issue.issue_type);
    JiraIssue {
        key,
        summary,
        issue_type,
        read: Some(issue),
    }
}

fn filter_issues(
    issues: Vec<JiraReadIssue>,
    project_key: &str,
    query: &SearchQuery,
) -> Vec<JiraIssue> {
    let prefix = format!("{project_key}-");
    issues
        .into_iter()
        .filter(|issue| issue.key.starts_with(&prefix))
        .filter(|issue| query.mode != SearchMode::Key || issue.key.starts_with(query.term.as_str()))
        .map(convert_issue)
        .collect()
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
    if manual {
        if let Err(problem) = tracker_project_key(&settings.tracker()) {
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

    let client = match build_client(
        &settings.tracker(),
        ClientSettings {
            attempts: COMMAND_ATTEMPTS,
            connect_timeout: COMMAND_REQUEST_TIMEOUT,
            request_timeout: COMMAND_REQUEST_TIMEOUT,
        },
    ) {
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
    let shown_query = sanitize(&normalized);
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

/// Completion lookup: any missing input, failure or timeout stays silent and
/// yields no candidates. One request attempt, no retries, no cache.
pub(crate) fn completion_issues(
    settings: &BranchSettings,
    current: &str,
) -> Option<Vec<JiraIssue>> {
    let client = build_client(
        &settings.tracker(),
        ClientSettings {
            attempts: 1,
            connect_timeout: COMPLETION_CONNECT_TIMEOUT,
            request_timeout: COMPLETION_REQUEST_TIMEOUT,
        },
    )
    .ok()?;
    let project_key = client.project_key();
    let query = build_search_query(current, project_key);
    let jql = build_search_jql(project_key, &query);
    let page = run_future(client.search_page(&jql, None)).ok()?;
    Some(filter_issues(page.issues, project_key, &query))
}

/// The read-only Jira lookup used by `kontor session key`.
pub(crate) struct SessionJira {
    client: JiraReadOnly,
    project_key: String,
}

impl SessionJira {
    /// Validate a caller-supplied key and require it to belong to the selected project.
    pub(crate) fn normalize_key(&self, raw: &str) -> Result<String, String> {
        let normalized = normalize_issue_key(raw);
        if TrackerKey::parse(&normalized).is_err() {
            return Err(format!("Invalid Jira issue key: {}", sanitize(raw)));
        }
        let prefix = format!("{}-", self.project_key);
        if !normalized.starts_with(&prefix) {
            return Err(format!(
                "{} is not in the selected project {}",
                sanitize(&normalized),
                self.project_key
            ));
        }
        Ok(normalized)
    }

    /// Read one issue through the existing read-only Jira client.
    pub(crate) fn issue(&self, raw: &str) -> Result<JiraReadIssue, String> {
        let normalized = self.normalize_key(raw)?;
        let outcome = run_future(self.client.issue(&normalized));
        match outcome {
            Ok(answer) => answer
                .issue
                .ok_or_else(|| format!("Jira issue {normalized} was not found.")),
            Err(failure) => {
                let (reason, details) = describe_failure(&failure, false);
                Err(format!(
                    "Jira could not read {normalized}: {reason}: {details}"
                ))
            }
        }
    }
}

/// Build the session-key Jira client from the selected project's tracker block.
pub(crate) fn session_jira(settings: &TrackerSettings) -> Result<SessionJira, String> {
    let client = build_client(
        settings,
        ClientSettings {
            attempts: COMMAND_ATTEMPTS,
            connect_timeout: COMMAND_REQUEST_TIMEOUT,
            request_timeout: COMMAND_REQUEST_TIMEOUT,
        },
    )?;
    let project_key = client.project_key().to_owned();
    Ok(SessionJira {
        client,
        project_key,
    })
}

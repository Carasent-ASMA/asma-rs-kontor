//! Shared direct Jira client setup, issue lookup and completion for the local
//! `kontor jira` and `kontor git branch` commands.
//!
//! The tracker site and project key come only from the selected project's
//! `project.tracker` block; the person's credentials come only from
//! `JIRA_EMAIL` and `JIRA_API_TOKEN`. Tokens and encoded login forms are never
//! printed, passed to Git or written to any file; user names and e-mail
//! addresses stay readable in diagnostics.

use std::time::Duration;

use kontor_core::branch::TrackerKey;
use kontor_jira::{JiraReadIssue, JiraReadLimits, JiraReadOnly, JiraRetryPolicy};

use super::config::TrackerSettings;

pub(crate) const COMMAND_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
pub(crate) const COMMAND_ATTEMPTS: u32 = 2;
pub(crate) const COMPLETION_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const COMPLETION_CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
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
/// space so words on either side stay separate.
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

/// Remove tokens and any joined or encoded login form from one server-supplied
/// plain or JSON value while keeping Jira user names and e-mail addresses
/// readable; Confluence logins stay redacted. Static command text is not passed
/// through this.
pub(crate) fn redact_secrets(text: &str) -> String {
    let mut secrets: Vec<String> = Vec::new();
    let mut add = |value: String| {
        if !value.is_empty() && !secrets.iter().any(|existing| existing == &value) {
            secrets.push(value);
        }
    };
    add(env_nonempty("JIRA_TOKEN").unwrap_or_default());
    for (email_var, token_var, hide_user) in [
        ("JIRA_EMAIL", "JIRA_API_TOKEN", false),
        ("CONFLUENCE_API_EMAIL", "CONFLUENCE_API_TOKEN", true),
    ] {
        let email = env_nonempty(email_var).unwrap_or_default();
        let token = env_nonempty(token_var).unwrap_or_default();
        let normalized = email
            .split_once('@')
            .map(|(before, _)| before.trim())
            .unwrap_or(email.as_str());
        if !token.is_empty() {
            add(token.clone());
            if !normalized.is_empty() {
                for user in [normalized, email.as_str()] {
                    if user.is_empty() {
                        continue;
                    }
                    let joined = format!("{user}:{token}");
                    let encoded = base64(joined.as_bytes());
                    add(format!("Bearer {encoded}"));
                    add(format!("Basic {encoded}"));
                    add(encoded);
                    add(joined);
                }
            }
        }
        if hide_user {
            add(email.clone());
            if normalized != email {
                add(normalized.to_owned());
            }
        }
    }
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.chars().count()));
    let mut result = text.to_owned();
    for secret in &secrets {
        result = result.replace(secret.as_str(), "[redacted]");
    }
    result
}

pub(crate) fn base64(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let third = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let triple = (first << 16) | (second << 8) | third;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3f) as usize] as char);
        }
        match chunk.len() {
            1 => out.push_str("=="),
            2 => out.push('='),
            _ => {}
        }
    }
    out
}

/// Sanitize and redact one server-supplied value for plain-text output.
pub(crate) fn safe_text(text: &str) -> String {
    sanitize(&redact_secrets(text))
}

pub(crate) fn normalize_issue_key(raw: &str) -> String {
    raw.trim().to_uppercase()
}

/// Case-insensitive comparison key matching Python's `str.casefold()` for
/// sharp-s and final sigma.
pub(crate) fn casefold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            'ß' | 'ẞ' => folded.push_str("ss"),
            'ς' => folded.push('σ'),
            _ => folded.extend(character.to_lowercase()),
        }
    }
    folded
}

pub(crate) fn looks_like_issue_key(value: &str) -> bool {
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

pub(crate) fn tracker_project_key(settings: &TrackerSettings) -> Result<String, String> {
    let Some(project_key) = settings
        .project_key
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

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClientSettings {
    pub attempts: u32,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl ClientSettings {
    pub(crate) const fn command() -> Self {
        Self {
            attempts: COMMAND_ATTEMPTS,
            connect_timeout: COMMAND_REQUEST_TIMEOUT,
            request_timeout: COMMAND_REQUEST_TIMEOUT,
        }
    }

    pub(crate) const fn completion() -> Self {
        Self {
            attempts: 1,
            connect_timeout: COMPLETION_CONNECT_TIMEOUT,
            request_timeout: COMPLETION_REQUEST_TIMEOUT,
        }
    }
}

pub(crate) fn build_client(
    settings: &TrackerSettings,
    limits: ClientSettings,
) -> Result<JiraReadOnly, String> {
    let project_key = tracker_project_key(settings)?;
    let site = settings
        .site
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
        if failure.failure == kontor_jira::JiraReadFailure::Configuration {
            format!("project.tracker.site is invalid: {}", failure.detail())
        } else if failure.failure == kontor_jira::JiraReadFailure::Credential {
            "JIRA_EMAIL or JIRA_API_TOKEN is not supported".to_owned()
        } else {
            format!("Jira read configuration failed: {}", failure.detail())
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchMode {
    Recent,
    Key,
    Summary,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchQuery {
    pub(crate) mode: SearchMode,
    pub(crate) term: String,
    pub(crate) tokens: Vec<String>,
}

/// The same newest / key-prefix / word searches the present completion and
/// `--from` lookup send: trailing `+` characters are stripped for the search
/// term, a project key prefix alone means newest, `KEY-<digits>` searches the
/// key, and anything else is split into alphanumeric summary terms ANDed
/// together.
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

pub(crate) fn convert_issue(issue: JiraReadIssue) -> JiraIssue {
    let key = issue.key.clone();
    let summary = safe_text(&issue.summary);
    let issue_type = safe_text(&issue.issue_type);
    JiraIssue {
        key,
        summary,
        issue_type,
        read: Some(issue),
    }
}

pub(crate) fn filter_issues(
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

/// Completion lookup: any missing input, failure or timeout stays silent and
/// yields no candidates. One request attempt, no retries, no cache.
pub(crate) fn completion_issues(
    settings: &TrackerSettings,
    current: &str,
) -> Option<Vec<JiraIssue>> {
    let client = build_client(settings, ClientSettings::completion()).ok()?;
    let project_key = client.project_key();
    let query = build_search_query(current, project_key);
    let jql = build_search_jql(project_key, &query);
    let page = run_future(client.search_page(&jql, None)).ok()?;
    Some(filter_issues(page.issues, project_key, &query))
}

use crate::async_run::run_future;

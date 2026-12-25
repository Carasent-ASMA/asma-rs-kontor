//! `kontor jira search`: one JSON page of project issues with the same shape,
//! selection, ordering and filtering as the present command.

use std::collections::HashSet;
use std::io::Write as _;

use kontor_jira::{JiraReadError, JiraReadFailure, JiraReadOnly};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::output::{self, ExitClass};

use super::client::{ClientSettings, build_client, redact_secrets, safe_text};
use super::config::load_tracker;
use super::picker::{
    ParsedPage, PickerIssue, PickerMode, PickerQuery, build_picker_jql, build_picker_query,
    parse_search_page, picker_issue_matches,
};

const PICKER_PAGE_LIMIT: usize = 50;
const PICKER_MAX_PAGES: usize = 200;
const PICKER_FIELDS: &str = "summary,issuetype,status,parent,created";

pub(crate) struct SearchOptions {
    pub query: String,
    pub issue_class: Option<String>,
    pub include_done: bool,
    pub limit: u32,
    pub config_dir: Option<String>,
}

#[derive(Debug)]
pub(super) struct Failure {
    reason: String,
    details: String,
}

impl Failure {
    fn new(reason: impl Into<String>, details: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            details: details.into(),
        }
    }
}

pub(crate) fn run(options: SearchOptions) -> ExitClass {
    process::install_interrupt_handler();
    let tracker = match load_tracker(options.config_dir.as_deref()) {
        Ok(tracker) => tracker,
        Err(problem) => {
            fail(&problem);
            return ExitClass::Unexpected;
        }
    };
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            fail(&problem);
            return ExitClass::Unexpected;
        }
    };
    let project_key = client.project_key().to_owned();
    let query = build_picker_query(&options.query);
    if query.mode == PickerMode::NoMatch {
        return emit_page(&[], false);
    }
    let limit = (options.limit as usize).clamp(1, PICKER_PAGE_LIMIT);
    let jql = build_picker_jql(
        &query,
        &project_key,
        options.issue_class.as_deref(),
        !options.include_done,
    );
    let outcome = run_future(run_future_interruptible(collect_issues(
        &client,
        &project_key,
        &jql,
        &query,
        options.issue_class.as_deref(),
        !options.include_done,
        limit,
    )));
    let mut issues = match outcome {
        Ok(Ok(issues)) => issues,
        Ok(Err(failure)) => {
            fail(&format!("{}: {}", failure.reason, failure.details));
            return ExitClass::Unexpected;
        }
        Err(Interrupted) => {
            fail("interrupted");
            return ExitClass::Code(130);
        }
    };
    issues.sort_by(|left, right| {
        right
            .created_utc
            .cmp(&left.created_utc)
            .then_with(|| left.key.cmp(&right.key))
    });
    let has_more = issues.len() > limit;
    issues.truncate(limit);
    emit_page(&issues, has_more)
}

async fn collect_issues(
    client: &JiraReadOnly,
    project_key: &str,
    jql: &str,
    query: &PickerQuery,
    issue_class: Option<&str>,
    open_only: bool,
    limit: usize,
) -> Result<Vec<PickerIssue>, Failure> {
    let page_size = (limit + 1).max(50) as u32;
    let mut collected = Vec::new();
    let mut seen_issues = HashSet::new();
    let mut seen_tokens = HashSet::new();
    let mut token: Option<String> = None;
    let mut finished = false;
    for _page in 0..PICKER_MAX_PAGES {
        let value = client
            .search_values_page(jql, PICKER_FIELDS, page_size, token.as_deref())
            .await
            .map_err(|error| read_failure(&error))?;
        let page: ParsedPage =
            parse_search_page(&value).map_err(|(reason, details)| Failure::new(reason, details))?;
        for issue in page.issues {
            if !picker_issue_matches(&issue, query, issue_class, open_only, project_key) {
                continue;
            }
            if !seen_issues.insert(issue.id.clone()) {
                continue;
            }
            collected.push(issue);
        }
        if collected.len() > limit {
            finished = true;
            break;
        }
        if page.is_last {
            finished = true;
            break;
        }
        token = Some(next_picker_token(page.next_token, &mut seen_tokens)?);
    }
    if !finished {
        return Err(Failure::new(
            "search too broad",
            format!("Jira search exceeded {PICKER_MAX_PAGES} pages"),
        ));
    }
    Ok(collected)
}

fn next_picker_token(
    next_token: Option<String>,
    seen_tokens: &mut HashSet<String>,
) -> Result<String, Failure> {
    let Some(token) = next_token else {
        return Err(Failure::new(
            "schema mismatch",
            "Jira search ended without a continuation token or isLast",
        ));
    };
    if !seen_tokens.insert(token.clone()) {
        return Err(Failure::new(
            "invalid response",
            "Jira search repeated a continuation token",
        ));
    }
    Ok(token)
}

fn read_failure(error: &JiraReadError) -> Failure {
    let http = |default: u16| format!("http {}", error.status.unwrap_or(default));
    match error.failure {
        JiraReadFailure::Permission => Failure::new(http(403), "Jira rejected the search request"),
        JiraReadFailure::NotFound => Failure::new("http 404", "Jira rejected the search request"),
        JiraReadFailure::Rejected => Failure::new(http(400), "Jira rejected the search request"),
        JiraReadFailure::RateLimited => Failure::new(http(503), "Jira rejected the search request"),
        JiraReadFailure::Timeout => Failure::new("timeout", "Jira search timed out"),
        JiraReadFailure::Transport => match error.status {
            Some(status) => {
                Failure::new(format!("http {status}"), "Jira rejected the search request")
            }
            None => Failure::new("network error", error.detail()),
        },
        JiraReadFailure::Malformed => {
            Failure::new("invalid response", "Jira returned non-JSON payload")
        }
        JiraReadFailure::Oversized => Failure::new("invalid response", error.detail()),
        JiraReadFailure::Bounded => Failure::new("search too broad", error.detail()),
        JiraReadFailure::Credential => Failure::new(
            "missing authentication",
            "Set JIRA_EMAIL and JIRA_API_TOKEN",
        ),
        JiraReadFailure::Configuration => Failure::new("invalid request", error.detail()),
    }
}

fn fail(message: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "❌ {}",
        safe_text(&format!("Jira search failed ({message})"))
    );
}

fn emit_page(issues: &[PickerIssue], has_more: bool) -> ExitClass {
    let mut text = String::from("{\"issues\": [");
    for (index, issue) in issues.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        text.push_str(&render_issue(issue));
    }
    text.push_str("], \"hasMore\": ");
    text.push_str(if has_more { "true" } else { "false" });
    text.push_str("}\n");
    output::emit_plain(&text)
}

fn render_issue(issue: &PickerIssue) -> String {
    let mut text = String::from("{\"id\": ");
    text.push_str(&json_string(&redact_secrets(&issue.id)));
    text.push_str(", \"key\": ");
    text.push_str(&json_string(&redact_secrets(&issue.key)));
    text.push_str(", \"summary\": ");
    text.push_str(&json_string(&redact_secrets(&issue.summary)));
    text.push_str(", \"created\": ");
    text.push_str(&json_string(&redact_secrets(&issue.created)));
    text.push_str(", \"type\": ");
    text.push_str(&json_string(&redact_secrets(&issue.issue_type)));
    text.push_str(", \"epic\": ");
    text.push_str(if issue.epic() { "true" } else { "false" });
    text.push_str(", \"status\": ");
    text.push_str(&json_string(&redact_secrets(&issue.status)));
    text.push_str(", \"statusCategory\": ");
    text.push_str(&json_string(&redact_secrets(&issue.status_category)));
    text.push_str(", \"open\": ");
    text.push_str(if issue.open() { "true" } else { "false" });
    text.push_str(", \"parent\": ");
    match &issue.parent {
        None => text.push_str("null"),
        Some(parent) => {
            text.push_str("{\"key\": ");
            text.push_str(&json_string(&redact_secrets(&parent.key)));
            text.push_str(", \"summary\": ");
            text.push_str(&json_string(&redact_secrets(&parent.summary)));
            text.push_str(", \"statusCategory\": ");
            text.push_str(&json_string(&redact_secrets(&parent.status_category)));
            text.push_str(", \"open\": ");
            text.push_str(if parent.open { "true" } else { "false" });
            text.push('}');
        }
    }
    text.push('}');
    text
}

/// Python's `json.dumps(..., ensure_ascii=False)` string escaping.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if (character as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_string_matches_python_escaping_for_controls_and_unicode() {
        let value = "a\"b\\c\nd\te\u{08}f\u{0c}g\u{1f}é😀";
        assert_eq!(
            json_string(value),
            "\"a\\\"b\\\\c\\nd\\te\\bf\\fg\\u001fé😀\""
        );
    }
}

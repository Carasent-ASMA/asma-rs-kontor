//! Shared output, failure classification and write-surface refusal for the
//! local Jira write commands.

use std::io::Write as _;

use kontor_jira::{JiraReadError, JiraReadFailure};

use serde_json::Value;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::output::ExitClass;

use super::client::safe_text;
use super::config::TrackerSettings;

pub(crate) const LEGACY_JIRA_WRITE_REASON: &str = "legacy_connector_unavailable";
const MAX_JIRA_REASON_CHARS: usize = 500;

pub(crate) fn info(message: &str) {
    let _ = writeln!(std::io::stdout(), "ℹ {}", safe_text(message));
}

pub(crate) fn success(message: &str) {
    let _ = writeln!(std::io::stdout(), "✅ {}", safe_text(message));
}

pub(crate) fn warn(message: &str) {
    let _ = writeln!(std::io::stdout(), "⚠ {}", safe_text(message));
}

pub(crate) fn warning(message: &str) {
    let _ = writeln!(std::io::stderr(), "⚠ {}", safe_text(message));
}

pub(crate) fn error(message: &str) {
    let _ = writeln!(std::io::stderr(), "❌ {}", safe_text(message));
}

pub(crate) fn usage_error(message: &str) -> ExitClass {
    let _ = writeln!(std::io::stderr(), "Error: {}", safe_text(message));
    ExitClass::Local
}

/// Pretty JSON in the same form as Python's `json.dumps(...,
/// ensure_ascii=True)`: every non-ASCII code point is written as a `\uXXXX`
/// escape (a surrogate pair above U+FFFF).
pub(crate) fn python_json_pretty(value: &Value) -> Option<String> {
    let pretty = serde_json::to_string_pretty(value).ok()?;
    let mut out = String::with_capacity(pretty.len());
    for character in pretty.chars() {
        if character.is_ascii() {
            out.push(character);
        } else {
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    Some(out)
}

fn is_configured_credential(raw: &str) -> bool {
    ["JIRA_EMAIL", "JIRA_API_TOKEN", "JIRA_TOKEN"]
        .iter()
        .any(|name| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .is_some_and(|value| !value.is_empty() && value == raw)
        })
}

/// Whether a Jira value looks like a login or display name instead of an
/// opaque account id.
pub(crate) fn looks_like_credential_or_address(raw: &str) -> bool {
    raw.contains('@') || is_configured_credential(raw)
}

pub(crate) enum SelfOutcome {
    Account(String),
    Interrupted,
    Failed(Failure),
}

pub(crate) fn read_self(client: &kontor_jira::JiraReadOnly) -> SelfOutcome {
    match run_future(run_future_interruptible(client.myself_value())) {
        Err(Interrupted) => SelfOutcome::Interrupted,
        Ok(Err(problem)) => SelfOutcome::Failed(myself_failure(&problem)),
        Ok(Ok(value)) => match value.as_object() {
            None => SelfOutcome::Failed(Failure::new(
                "schema mismatch",
                "Jira /myself payload was not a JSON object",
            )),
            Some(payload) => match payload
                .get("accountId")
                .and_then(Value::as_str)
                .filter(|account| !account.is_empty())
            {
                Some(account) if !looks_like_credential_or_address(account) => {
                    SelfOutcome::Account(account.to_owned())
                }
                Some(_) => SelfOutcome::Failed(Failure::new(
                    "schema mismatch",
                    "Jira /myself payload carried a credential-like accountId",
                )),
                None => SelfOutcome::Failed(Failure::new(
                    "schema mismatch",
                    "Jira /myself payload carried no accountId",
                )),
            },
        },
    }
}

fn server_detail(error: &JiraReadError, fallback: &'static str) -> String {
    let Some(reason) = error.server_reason() else {
        return fallback.to_owned();
    };
    let cleaned = safe_text(reason);
    let mut bounded: String = cleaned.chars().take(MAX_JIRA_REASON_CHARS).collect();
    if cleaned.chars().count() > MAX_JIRA_REASON_CHARS {
        bounded.push('…');
    }
    if bounded.trim().is_empty() {
        fallback.to_owned()
    } else {
        bounded
    }
}

/// An explicit assignee must be a Jira account id, never a display name, an
/// e-mail address or one of the configured credentials.
pub(crate) fn validate_assignee_target(raw: &str) -> Result<(), String> {
    if raw == "self" {
        return Ok(());
    }
    if raw.is_empty()
        || looks_like_credential_or_address(raw)
        || raw
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(
            "assignee must be a Jira accountId or self; names and e-mail addresses are not accepted"
                .to_owned(),
        );
    }
    Ok(())
}

/// Refuse a direct Jira write where Kontor governs the work, using the same
/// rule and refusal text as the status change. A dry run writes nothing.
pub(crate) fn refuse_if_governed(
    tracker: &TrackerSettings,
    operation: &str,
    dry_run: bool,
) -> Option<ExitClass> {
    if dry_run {
        return None;
    }
    let project_key = tracker
        .project_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    match crate::surface::kontor_governs(project_key) {
        Ok(false) => None,
        Ok(true) => {
            error(&format!(
                "Jira {operation} failed: {LEGACY_JIRA_WRITE_REASON}"
            ));
            let variable = crate::surface::surface_variable(project_key);
            info(&format!(
                "direct Jira writes moved to Kontor; use the native Kontor Jira materialization or ticket-reconciliation operation, or run on the Paseo-direct surface ({variable}=paseo) where the CLI writes Jira itself"
            ));
            Some(ExitClass::Unexpected)
        }
        Err(text) => {
            error(&text);
            Some(ExitClass::Unexpected)
        }
    }
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub reason: String,
    pub details: String,
}

impl Failure {
    pub(crate) fn new(reason: impl Into<String>, details: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            details: details.into(),
        }
    }
}

pub(crate) fn report_failure(operation: &str, failure: &Failure) {
    error(&format!(
        "Jira {operation} failed: {}: {}",
        failure.reason, failure.details
    ));
}

pub(crate) fn client_problem(problem: String) -> Failure {
    if problem.contains("JIRA_EMAIL") || problem.contains("JIRA_API_TOKEN") {
        Failure::new(
            "missing authentication",
            "Set JIRA_EMAIL and JIRA_API_TOKEN",
        )
    } else {
        Failure::new("missing configuration", problem)
    }
}

const ACCEPTED_UNREADABLE: &str = "Jira accepted the request but the answer could not be read";

fn accepted_unreadable() -> Failure {
    Failure::new("invalid response", ACCEPTED_UNREADABLE)
}

fn read_failure(error: &JiraReadError, request: &str) -> Failure {
    let rejected = format!("Jira rejected {request}");
    match error.status {
        Some(status) if (200..300).contains(&status) => accepted_unreadable(),
        Some(status) if (300..400).contains(&status) => Failure::new(
            format!("http {status}"),
            "Jira redirected the request and redirects are not followed",
        ),
        Some(status) if (400..500).contains(&status) => {
            Failure::new(format!("http {status}"), rejected)
        }
        Some(status) if status >= 500 => Failure::new(
            format!("http {status}"),
            "Jira failed while processing the request",
        ),
        _ => match error.failure {
            JiraReadFailure::Permission => {
                Failure::new(format!("http {}", error.status.unwrap_or(403)), rejected)
            }
            JiraReadFailure::NotFound => Failure::new("http 404", rejected),
            JiraReadFailure::Rejected => {
                Failure::new(format!("http {}", error.status.unwrap_or(400)), rejected)
            }
            JiraReadFailure::RateLimited => Failure::new(
                format!("http {}", error.status.unwrap_or(503)),
                "Jira failed while processing the request",
            ),
            JiraReadFailure::Timeout => Failure::new("timeout", "Jira request timed out"),
            JiraReadFailure::Transport => Failure::new("network error", error.detail()),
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
        },
    }
}

pub(crate) fn lookup_failure(error: &JiraReadError) -> Failure {
    read_failure(error, "request")
}

pub(crate) fn myself_failure(error: &JiraReadError) -> Failure {
    read_failure(error, "the /myself request")
}

pub(crate) fn create_failure(error: &JiraReadError) -> Failure {
    match error.status {
        Some(status) if (200..300).contains(&status) => {
            let detail = if error.missing_issue_key() {
                "Jira accepted the request but did not return an issue key"
            } else {
                ACCEPTED_UNREADABLE
            };
            Failure::new("invalid response", detail)
        }
        Some(status) if (300..400).contains(&status) => Failure::new(
            format!("http {status}"),
            "Jira redirected the create request",
        ),
        Some(status) if (400..500).contains(&status) => Failure::new(
            format!("http {status}"),
            server_detail(error, "Jira rejected the create"),
        ),
        Some(status) if status >= 500 => Failure::new(
            format!("http {status}"),
            "Jira failed while processing the create request",
        ),
        _ => match error.failure {
            JiraReadFailure::Timeout => Failure::new("timeout", "request timed out"),
            JiraReadFailure::Transport => Failure::new("network error", error.detail()),
            JiraReadFailure::Permission | JiraReadFailure::NotFound | JiraReadFailure::Rejected => {
                Failure::new(
                    format!("http {}", error.status.unwrap_or(400)),
                    server_detail(error, "Jira rejected the create"),
                )
            }
            JiraReadFailure::RateLimited => Failure::new(
                format!("http {}", error.status.unwrap_or(503)),
                "Jira failed while processing the create request",
            ),
            JiraReadFailure::Malformed => {
                Failure::new("invalid response", "Jira returned non-JSON payload")
            }
            JiraReadFailure::Oversized => Failure::new("invalid response", error.detail()),
            JiraReadFailure::Credential => Failure::new(
                "missing authentication",
                "Set JIRA_EMAIL and JIRA_API_TOKEN",
            ),
            JiraReadFailure::Configuration => Failure::new("invalid request", error.detail()),
            JiraReadFailure::Bounded => Failure::new("search too broad", error.detail()),
        },
    }
}

pub(crate) fn update_failure(error: &JiraReadError) -> Failure {
    match error.status {
        Some(status) if (200..300).contains(&status) => accepted_unreadable(),
        Some(status) if (300..400).contains(&status) => Failure::new(
            format!("http {status}"),
            "Jira redirected the field update request",
        ),
        Some(status) if (400..500).contains(&status) => Failure::new(
            format!("http {status}"),
            server_detail(error, "Jira rejected field update request"),
        ),
        Some(status) if status >= 500 => Failure::new(
            format!("http {status}"),
            "Jira failed while processing the field update request",
        ),
        _ => match error.failure {
            JiraReadFailure::Timeout => {
                Failure::new("timeout", "Jira field update request timed out")
            }
            JiraReadFailure::Transport => Failure::new("network error", error.detail()),
            JiraReadFailure::Permission | JiraReadFailure::NotFound | JiraReadFailure::Rejected => {
                Failure::new(
                    format!("http {}", error.status.unwrap_or(400)),
                    server_detail(error, "Jira rejected field update request"),
                )
            }
            JiraReadFailure::RateLimited => Failure::new(
                format!("http {}", error.status.unwrap_or(503)),
                "Jira failed while processing the field update request",
            ),
            JiraReadFailure::Malformed => {
                Failure::new("invalid response", "Jira returned non-JSON payload")
            }
            JiraReadFailure::Oversized => Failure::new("invalid response", error.detail()),
            JiraReadFailure::Credential => Failure::new(
                "missing authentication",
                "Set JIRA_EMAIL and JIRA_API_TOKEN",
            ),
            JiraReadFailure::Configuration => Failure::new("invalid request", error.detail()),
            JiraReadFailure::Bounded => Failure::new("search too broad", error.detail()),
        },
    }
}

/// Whether a write answer leaves the effect unknown: a server failure, a lost
/// connection or a timeout. Such a write is never repeated.
pub(crate) fn update_answer_is_unclear(error: &JiraReadError) -> bool {
    match error.status {
        Some(status) => status >= 500,
        None => matches!(
            error.failure,
            JiraReadFailure::Timeout | JiraReadFailure::Transport
        ),
    }
}

pub(crate) fn create_answer_is_unclear(error: &JiraReadError) -> bool {
    update_answer_is_unclear(error)
        || error
            .status
            .is_some_and(|status| (200..300).contains(&status))
}

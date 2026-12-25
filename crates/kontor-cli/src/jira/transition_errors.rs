//! Failure classification and status payload parsing for `jira transition`.

use kontor_jira::{JiraReadError, JiraReadFailure};
use serde_json::Value;

pub(crate) struct Failure {
    pub(crate) reason: String,
    pub(crate) details: String,
}

impl Failure {
    pub(crate) fn new(reason: impl Into<String>, details: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            details: details.into(),
        }
    }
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

fn http_failure(error: &JiraReadError, request: &str) -> Failure {
    let http = |default: u16| format!("http {}", error.status.unwrap_or(default));
    match error.failure {
        JiraReadFailure::Permission => Failure::new(http(403), format!("Jira rejected {request}")),
        JiraReadFailure::NotFound => Failure::new("http 404", format!("Jira rejected {request}")),
        JiraReadFailure::Rejected => Failure::new(http(400), format!("Jira rejected {request}")),
        JiraReadFailure::RateLimited => Failure::new(http(503), format!("Jira rejected {request}")),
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
        JiraReadFailure::Configuration => Failure::new("missing configuration", error.detail()),
    }
}

pub(super) fn lookup_read_failure(error: &JiraReadError) -> Failure {
    http_failure(error, "transition list request")
}

pub(crate) fn status_read_failure(error: &JiraReadError) -> Failure {
    http_failure(error, "issue status request")
}

pub(super) fn apply_failure(error: &JiraReadError) -> Failure {
    if let Some(status) = error.status
        && matches!(
            error.failure,
            JiraReadFailure::Permission
                | JiraReadFailure::NotFound
                | JiraReadFailure::Rejected
                | JiraReadFailure::RateLimited
                | JiraReadFailure::Transport
        )
    {
        return Failure::new(format!("http {status}"), format!("HTTP {status}"));
    }
    match error.failure {
        JiraReadFailure::Timeout => Failure::new("timeout", "request timed out"),
        JiraReadFailure::Transport => Failure::new("network error", error.detail()),
        JiraReadFailure::Credential => Failure::new(
            "missing authentication",
            "Set JIRA_EMAIL and JIRA_API_TOKEN",
        ),
        JiraReadFailure::Configuration => Failure::new("missing configuration", error.detail()),
        _ => Failure::new("invalid response", error.detail()),
    }
}

pub(crate) fn parse_status_payload(payload: &Value) -> Result<(String, String), Failure> {
    let fields = payload
        .as_object()
        .and_then(|root| root.get("fields"))
        .and_then(Value::as_object);
    let Some(status) = fields
        .and_then(|fields| fields.get("status"))
        .and_then(Value::as_object)
    else {
        return Err(Failure::new(
            "schema mismatch",
            "Jira issue payload has no status object",
        ));
    };
    let Some(category) = status.get("statusCategory").and_then(Value::as_object) else {
        return Err(Failure::new(
            "schema mismatch",
            "Jira status payload has no statusCategory object",
        ));
    };
    if category
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())
        .is_none()
    {
        return Err(Failure::new(
            "schema mismatch",
            "Jira status payload has no statusCategory.key",
        ));
    }
    let name = status.get("name").and_then(Value::as_str).unwrap_or("");
    let category_key = category
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Ok((name.to_owned(), category_key.to_owned()))
}

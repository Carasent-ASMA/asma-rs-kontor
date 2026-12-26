//! Shared Confluence context, destination parsing and error wording.

use kontor_jira::confluence::ConfluenceClient;
use kontor_jira::{JiraReadError, JiraReadFailure, JiraReadLimits};

use crate::jira::client::{ClientSettings, safe_text};

use super::settings::{load_base_url, load_credentials, load_space};

/// Build the bounded client from selected configuration and environment login.
pub(crate) fn build_client(
    config_dir: Option<&str>,
    limits: ClientSettings,
) -> Result<ConfluenceClient, String> {
    let base_url = load_base_url(config_dir)?;
    let (email, token) = load_credentials()?;
    let read_limits = JiraReadLimits {
        connect_timeout: limits.connect_timeout,
        request_timeout: limits.request_timeout,
        ..JiraReadLimits::default()
    };
    ConfluenceClient::with_credentials(base_url, email, token, read_limits).map_err(|failure| {
        if failure.failure == JiraReadFailure::Credential {
            "Confluence credentials are not supported".to_owned()
        } else {
            safe_text(&format!(
                "Confluence address or settings are invalid: {}",
                failure.detail()
            ))
        }
    })
}

pub(crate) fn load_default_space(config_dir: Option<&str>) -> Result<String, String> {
    load_space(config_dir)
}

pub(crate) fn error_text(failure: &JiraReadError) -> String {
    if let Some(status) = failure.status {
        if let Some(reason) = failure.server_reason() {
            return format!(
                "Confluence API error (HTTP {status}): {}",
                safe_text(reason)
            );
        }
        if (200..300).contains(&status) {
            return format!(
                "Confluence accepted the request but the answer could not be read (HTTP {status}): {}",
                failure.detail()
            );
        }
    }
    match failure.failure {
        JiraReadFailure::Permission => format!(
            "Confluence API error (HTTP {}): credential refused",
            failure.status.unwrap_or(401)
        ),
        JiraReadFailure::NotFound => "Confluence API error (HTTP 404): not found".to_owned(),
        JiraReadFailure::Timeout => "Confluence request timed out".to_owned(),
        JiraReadFailure::Transport => {
            "Failed to connect to Confluence: the request transport failed".to_owned()
        }
        JiraReadFailure::Oversized => "Confluence returned an oversized response".to_owned(),
        JiraReadFailure::Malformed => {
            format!(
                "Confluence returned a malformed response: {}",
                failure.detail()
            )
        }
        JiraReadFailure::Configuration => {
            format!("Confluence configuration error: {}", failure.detail())
        }
        JiraReadFailure::Credential => "Confluence credentials are not supported".to_owned(),
        JiraReadFailure::RateLimited => format!(
            "Confluence API error (HTTP {}): service unavailable",
            failure.status.unwrap_or(503)
        ),
        JiraReadFailure::Rejected => format!(
            "Confluence API error (HTTP {}): request rejected",
            failure.status.unwrap_or(400)
        ),
        JiraReadFailure::Bounded => failure.detail().to_owned(),
    }
}

/// Whether a segment looks like a Confluence space key.
#[must_use]
pub(crate) fn looks_like_space_key(value: &str) -> bool {
    (2..=10).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// Parse a destination into `(space_key, parent_path)` as today.
#[must_use]
pub(crate) fn parse_destination(destination: &str, default_space: &str) -> (String, String) {
    let destination = destination.trim();
    if let Some((first, rest)) = destination.split_once('/') {
        let first_segment = first.trim();
        let upper = first_segment.to_uppercase();
        if looks_like_space_key(&upper) {
            return (upper, rest.trim().trim_end_matches('/').to_owned());
        }
        return (
            default_space.to_owned(),
            destination.trim_end_matches('/').to_owned(),
        );
    }
    (default_space.to_owned(), destination.to_owned())
}

/// Parse and validate the destination, falling back to the default space.
pub(crate) async fn resolve_destination(
    client: &ConfluenceClient,
    destination: &str,
    default_space: &str,
) -> Result<(String, String), JiraReadError> {
    let (space_key, parent_path) = parse_destination(destination, default_space);
    if space_key != default_space && !client.space_exists(&space_key).await? {
        return Ok((
            default_space.to_owned(),
            destination.trim().trim_end_matches('/').to_owned(),
        ));
    }
    Ok((space_key, parent_path))
}

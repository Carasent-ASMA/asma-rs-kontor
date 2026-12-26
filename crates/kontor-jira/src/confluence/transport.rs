//! Bounded HTTP transport for the Confluence client.

use futures::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{Method, StatusCode, Url};
use secrecy::ExposeSecret;
use serde_json::Value;

use crate::read_only::{JiraReadError, JiraReadFailure, JiraReadStats};

use super::{ConfluenceClient, configuration};

impl ConfluenceClient {
    pub(super) async fn write_json(
        &self,
        method: Method,
        path: &str,
        body: &Value,
    ) -> Result<(Value, u16), JiraReadError> {
        let url = self.url(path, &[])?;
        let response = self
            .send(
                method,
                url,
                Some(body.to_string().into_bytes()),
                Some("application/json".to_owned()),
                None,
            )
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.failure_from_response(response).await);
        }
        let stats = JiraReadStats {
            requests: 1,
            last_status: Some(status.as_u16()),
            ..JiraReadStats::default()
        };
        let bytes = self.read_bounded(response, &stats).await?;
        if bytes.is_empty() {
            return Err(JiraReadError::with_status(
                JiraReadFailure::Malformed,
                status.as_u16(),
                stats,
                "Confluence accepted the request but returned no page",
            ));
        }
        let value = serde_json::from_slice(&bytes).map_err(|_| {
            JiraReadError::with_status(
                JiraReadFailure::Malformed,
                status.as_u16(),
                stats.clone(),
                "Confluence returned a malformed JSON response",
            )
        })?;
        Ok((value, status.as_u16()))
    }

    pub(super) async fn get_json(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Value, JiraReadError> {
        let url = self.url(path, query)?;
        self.get_json_url(url).await
    }

    pub(super) async fn get_json_url(&self, url: Url) -> Result<Value, JiraReadError> {
        let response = self.send(Method::GET, url, None, None, None).await?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.failure_from_response(response).await);
        }
        let stats = JiraReadStats {
            requests: 1,
            last_status: Some(status.as_u16()),
            ..JiraReadStats::default()
        };
        let bytes = self.read_bounded(response, &stats).await?;
        if bytes.is_empty() {
            return Err(JiraReadError::with_status(
                JiraReadFailure::Malformed,
                status.as_u16(),
                stats,
                "Confluence returned an empty response",
            ));
        }
        serde_json::from_slice(&bytes).map_err(|_| {
            JiraReadError::with_status(
                JiraReadFailure::Malformed,
                status.as_u16(),
                stats.clone(),
                "Confluence returned a malformed JSON response",
            )
        })
    }

    pub(super) fn resolve_next(&self, next: &str) -> Result<Url, JiraReadError> {
        let joined = self
            .origin
            .join(next)
            .map_err(|_| configuration("pagination link"))?;
        if !same_origin(&joined, &self.origin) {
            return Err(configuration("pagination origin"));
        }
        let base_path = self.origin.path().trim_end_matches('/');
        let path = joined.path();
        if !base_path.is_empty() && path != base_path && !path.starts_with(&format!("{base_path}/"))
        {
            return Err(configuration("pagination path"));
        }
        if !joined.username().is_empty()
            || joined.password().is_some()
            || joined.fragment().is_some()
        {
            return Err(configuration("pagination link"));
        }
        Ok(joined)
    }

    pub(super) fn url(&self, path: &str, query: &[(&str, String)]) -> Result<Url, JiraReadError> {
        let mut url = Url::parse(&format!("{}/{}", self.base, path.trim_start_matches('/')))
            .map_err(|_| configuration("request URL"))?;
        if !same_origin(&url, &self.origin) {
            return Err(configuration("request origin"));
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    pub(super) async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        content_type: Option<String>,
        atlassian_token: Option<&str>,
    ) -> Result<reqwest::Response, JiraReadError> {
        let mut request = self
            .client
            .request(method, url)
            .basic_auth(
                self.credentials.email.expose_secret(),
                Some(self.credentials.api_token.expose_secret()),
            )
            .header(ACCEPT, "application/json");
        if let Some(content_type) = content_type {
            request = request.header(CONTENT_TYPE, content_type);
        }
        if let Some(token) = atlassian_token {
            request = request.header("X-Atlassian-Token", token);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        request.send().await.map_err(|error| {
            let failure = if error.is_timeout() {
                JiraReadFailure::Timeout
            } else {
                JiraReadFailure::Transport
            };
            JiraReadError::new(
                failure,
                JiraReadStats::default(),
                if failure == JiraReadFailure::Timeout {
                    "the Confluence request exceeded its request bound"
                } else {
                    "the Confluence transport failed"
                },
            )
        })
    }

    pub(super) async fn read_bounded(
        &self,
        response: reqwest::Response,
        stats: &JiraReadStats,
    ) -> Result<Vec<u8>, JiraReadError> {
        let status = response.status().as_u16();
        if response
            .content_length()
            .is_some_and(|length| length > self.limits.max_response_bytes as u64)
        {
            return Err(JiraReadError::with_status(
                JiraReadFailure::Oversized,
                status,
                stats.clone(),
                "Confluence returned an oversized response",
            ));
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| {
                JiraReadError::with_status(
                    JiraReadFailure::Transport,
                    status,
                    stats.clone(),
                    "the Confluence response body failed",
                )
            })?;
            if bytes.len().saturating_add(chunk.len()) > self.limits.max_response_bytes {
                return Err(JiraReadError::with_status(
                    JiraReadFailure::Oversized,
                    status,
                    stats.clone(),
                    "Confluence returned an oversized response",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub(super) async fn failure_from_response(&self, response: reqwest::Response) -> JiraReadError {
        let status = response.status();
        let stats = JiraReadStats {
            requests: 1,
            last_status: Some(status.as_u16()),
            ..JiraReadStats::default()
        };
        let body = self.read_bounded(response, &stats).await.ok();
        let reason = body.as_deref().and_then(error_reason);
        let failure = status_failure(status);
        let error = JiraReadError::with_status(
            failure,
            status.as_u16(),
            stats,
            status_detail(status, failure),
        );
        match reason {
            Some(reason) => error.with_server_reason(reason),
            None => error,
        }
    }
}

fn status_failure(status: StatusCode) -> JiraReadFailure {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => JiraReadFailure::Permission,
        StatusCode::NOT_FOUND => JiraReadFailure::NotFound,
        StatusCode::TOO_MANY_REQUESTS => JiraReadFailure::RateLimited,
        status if status.is_server_error() => JiraReadFailure::RateLimited,
        status if status.is_redirection() => JiraReadFailure::Rejected,
        status if status.is_client_error() => JiraReadFailure::Rejected,
        _ => JiraReadFailure::Transport,
    }
}

fn status_detail(status: StatusCode, failure: JiraReadFailure) -> &'static str {
    match failure {
        JiraReadFailure::Permission => "Confluence refused this credential",
        JiraReadFailure::NotFound => "Confluence does not answer for this address",
        JiraReadFailure::RateLimited => "Confluence failed while processing the request",
        _ if status.is_redirection() => "Confluence redirects are not followed",
        _ if status.is_client_error() => "Confluence rejected the request",
        _ => "Confluence returned a non-success status",
    }
}

pub(super) fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme() == right.scheme()
        && left.host_str() == right.host_str()
        && left.port_or_known_default() == right.port_or_known_default()
}

fn error_reason(bytes: &[u8]) -> Option<String> {
    let text = match serde_json::from_slice::<Value>(bytes) {
        Ok(value) => {
            if let Some(message) = value
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| value.get("errorMessage").and_then(Value::as_str))
                .map(str::trim)
                .filter(|message| !message.is_empty())
            {
                message.to_owned()
            } else {
                let messages = value.get("errorMessages").and_then(Value::as_array)?;
                messages
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|message| !message.is_empty())
                    .collect::<Vec<_>>()
                    .join("; ")
            }
        }
        Err(_) => String::from_utf8_lossy(bytes).trim().to_owned(),
    };
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(500).collect())
}

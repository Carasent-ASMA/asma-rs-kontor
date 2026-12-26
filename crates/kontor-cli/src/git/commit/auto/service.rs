//! HTTP client for the configured commit-message service.
//!
//! The URL must be HTTPS except for localhost/127.0.0.1, redirects are never
//! followed, the request has a 90-second bound, the answer has a byte limit,
//! and service and Jira logins are redacted from every reason that can be
//! printed.

use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Url};
use serde_json::Value;

use super::Settings;

pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
pub(super) const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;
const MAX_REASON_CHARS: usize = 240;

pub(crate) enum Outcome {
    Answer(String),
    Failed(String),
    Interrupted,
}

#[derive(Clone, Copy)]
struct Labels<'a> {
    setting: &'a str,
    noun: &'a str,
}

struct Resolved {
    url: Url,
    encoded: String,
    secrets: Vec<String>,
}

fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn env_value(name: &str, role: &str, labels: Labels<'_>) -> Result<String, String> {
    if name.is_empty() {
        return Err(format!(
            "{} {role} environment variable is not configured",
            labels.noun
        ));
    }
    if !valid_env_name(name) {
        return Err(format!(
            "{} {role} environment variable name is invalid",
            labels.noun
        ));
    }
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is not set"))
}

fn service_url(raw: &str, labels: Labels<'_>) -> Result<Url, String> {
    let trimmed = raw.trim();
    let setting = labels.setting;
    if trimmed.is_empty() {
        return Err(format!("{setting}.service is not configured"));
    }
    let url =
        Url::parse(trimmed).map_err(|_| format!("{setting}.service is not an absolute URL"))?;
    if url.host_str().is_none() {
        return Err(format!("{setting}.service is not an absolute URL"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{setting}.service must not contain credentials"));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" => {
            let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
            if host == "localhost" || host == "127.0.0.1" {
                Ok(url)
            } else {
                Err(format!(
                    "{setting}.service must use https except on localhost or 127.0.0.1"
                ))
            }
        }
        _ => Err(format!("{setting}.service must be an absolute https URL")),
    }
}

fn resolve(settings: &Settings, labels: Labels<'_>) -> Result<Resolved, String> {
    let setting = labels.setting;
    let service = settings
        .service
        .as_deref()
        .ok_or_else(|| format!("{setting}.service is not configured"))?;
    let url = service_url(service, labels)?;
    let token_env = settings
        .token_env_name()
        .ok_or_else(|| format!("{setting}.token_env is not configured"))?;
    let user_name = settings.user_env_name();
    let raw_user = env_value(user_name, "user", labels)?;
    let normalized_user = match raw_user.split_once('@') {
        Some((before, _)) => before.trim().to_owned(),
        None => raw_user.clone(),
    };
    if normalized_user.is_empty() {
        return Err(format!("{user_name} does not name a user"));
    }
    let token = env_value(token_env, "token", labels)?;
    let encoded = crate::jira::client::base64(format!("{normalized_user}:{token}").as_bytes());
    let authorization = format!("Bearer {encoded}");
    let mut secrets = vec![
        authorization,
        format!("Basic {encoded}"),
        encoded.clone(),
        token.clone(),
        format!("{normalized_user}:{token}"),
    ];
    if raw_user != normalized_user {
        let raw_encoded = crate::jira::client::base64(format!("{raw_user}:{token}").as_bytes());
        secrets.push(format!("Bearer {raw_encoded}"));
        secrets.push(format!("Basic {raw_encoded}"));
        secrets.push(raw_encoded);
        secrets.push(format!("{raw_user}:{token}"));
    }
    secrets.retain(|secret| !secret.is_empty());
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.chars().count()));
    Ok(Resolved {
        url,
        encoded,
        secrets,
    })
}

fn redact(text: &str, secrets: &[String]) -> String {
    let mut result = text.to_owned();
    for secret in secrets {
        result = result.replace(secret.as_str(), "[redacted]");
    }
    result
}

fn one_line(text: &str, max_chars: usize) -> String {
    let mut output = String::new();
    let mut last_space = false;
    for character in text.chars() {
        let mapped = if character.is_control() || character.is_whitespace() {
            ' '
        } else {
            character
        };
        if mapped == ' ' {
            if !output.is_empty() && !last_space {
                output.push(' ');
            }
            last_space = true;
        } else {
            output.push(mapped);
            last_space = false;
        }
    }
    let trimmed = output.trim();
    if trimmed.chars().count() > max_chars {
        let shortened: String = trimmed.chars().take(max_chars).collect();
        format!("{}...", shortened.trim_end())
    } else {
        trimmed.to_owned()
    }
}

fn timeout_reason(timeout: Duration, labels: Labels<'_>) -> String {
    if timeout.as_secs() > 0 {
        format!(
            "{} service timed out after {} seconds",
            labels.noun,
            timeout.as_secs()
        )
    } else {
        format!(
            "{} service timed out after {} milliseconds",
            labels.noun,
            timeout.as_millis()
        )
    }
}

fn transport_reason(error: &reqwest::Error, timeout: Duration, labels: Labels<'_>) -> String {
    if error.is_timeout() {
        timeout_reason(timeout, labels)
    } else if error.is_connect() {
        format!("{} service could not be reached", labels.noun)
    } else {
        format!("{} service request failed", labels.noun)
    }
}

async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
    timeout: Duration,
    labels: Labels<'_>,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(format!(
            "{} service answer exceeded {limit} bytes",
            labels.noun
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_reason(&error, timeout, labels))?
    {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(format!(
                "{} service answer exceeded {limit} bytes",
                labels.noun
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn error_detail(body: &[u8], secrets: &[String]) -> String {
    if body.is_empty() {
        return String::new();
    }
    let text = String::from_utf8_lossy(body);
    let raw = match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(mapping)) => mapping
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        _ => text.into_owned(),
    };
    let service_safe = redact(&raw, secrets);
    one_line(&crate::jira::client::redact_secrets(&service_safe), 200)
}

async fn post(
    resolved: Resolved,
    prompt: String,
    timeout: Duration,
    labels: Labels<'_>,
) -> Result<String, String> {
    let noun = labels.noun;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .no_proxy()
        .build()
        .map_err(|_| format!("{noun} service client could not be created"))?;
    let payload = serde_json::json!({ "prompt": prompt });
    let encoded =
        serde_json::to_vec(&payload).map_err(|_| format!("{noun} request could not be encoded"))?;
    let operation = async {
        let response = client
            .post(resolved.url.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", resolved.encoded))
            .body(encoded)
            .send()
            .await
            .map_err(|error| transport_reason(&error, timeout, labels))?;
        let status = response.status();
        if status.is_redirection() {
            return Err(format!(
                "{noun} service refused redirect (HTTP {})",
                status.as_u16()
            ));
        }
        if !status.is_success() {
            let detail = match read_body(response, MAX_ERROR_BODY_BYTES, timeout, labels).await {
                Ok(body) => error_detail(&body, &resolved.secrets),
                Err(_) => String::new(),
            };
            if detail.is_empty() {
                return Err(format!("{noun} service returned HTTP {}", status.as_u16()));
            }
            return Err(format!(
                "{noun} service returned HTTP {}: {detail}",
                status.as_u16()
            ));
        }
        let body = read_body(response, MAX_RESPONSE_BYTES, timeout, labels).await?;
        let text = String::from_utf8(body)
            .map_err(|_| format!("{noun} service returned invalid UTF-8"))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| format!("{noun} service returned invalid JSON"))?;
        let Some(mapping) = value.as_object() else {
            return Err(format!("{noun} service returned an unexpected payload"));
        };
        let Some(content) = mapping.get("content").and_then(Value::as_str) else {
            return Err(format!("{noun} service returned no content string"));
        };
        if content.trim().is_empty() {
            return Err(format!("{noun} service returned empty content"));
        }
        Ok(content.to_owned())
    };
    match tokio::time::timeout(timeout, operation).await {
        Err(_) => Err(timeout_reason(timeout, labels)),
        Ok(result) => result,
    }
}

pub(super) fn generate(settings: &Settings, prompt: &str) -> Outcome {
    generate_for(settings, "project.commit_message", "commit message", prompt)
}

pub(crate) fn generate_for(
    settings: &Settings,
    setting: &str,
    noun: &str,
    prompt: &str,
) -> Outcome {
    let labels = Labels { setting, noun };
    let resolved = match resolve(settings, labels) {
        Ok(resolved) => resolved,
        Err(reason) => return Outcome::Failed(reason),
    };
    let result = crate::async_run::run_future(crate::async_run::run_future_interruptible(post(
        resolved,
        prompt.to_owned(),
        REQUEST_TIMEOUT,
        labels,
    )));
    match result {
        Err(crate::async_run::Interrupted) => Outcome::Interrupted,
        Ok(Ok(answer)) => Outcome::Answer(answer),
        Ok(Err(reason)) => Outcome::Failed(reason),
    }
}

/// Build one reason line for the fallback warning.
pub(crate) fn reason_line(reason: &str) -> String {
    one_line(
        &crate::jira::client::redact_secrets(reason),
        MAX_REASON_CHARS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn request_bounds_are_ninety_seconds_and_sixty_four_kibibytes() {
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(90));
        assert_eq!(MAX_RESPONSE_BYTES, 65_536);
    }

    #[test]
    fn service_url_requires_https_except_local_loopback() {
        let labels = Labels {
            setting: "project.commit_message",
            noun: "commit message",
        };
        assert!(service_url("https://service.example/generate-commit", labels).is_ok());
        assert!(service_url("http://127.0.0.1:8080/generate", labels).is_ok());
        assert!(service_url("http://localhost:8080/generate", labels).is_ok());
        assert!(service_url("http://service.example/generate-commit", labels).is_err());
        assert!(service_url("http://127.0.0.2:8080/generate", labels).is_err());
        assert!(service_url("ftp://service.example/generate-commit", labels).is_err());
        assert!(service_url("relative/path", labels).is_err());
        assert!(service_url("https://user:pass@service.example/generate", labels).is_err());
    }

    #[test]
    fn redaction_hides_header_token_joined_and_encoded_forms_but_keeps_user_readable() {
        let secrets = vec![
            "Bearer c2VjcmV0".to_owned(),
            "c2VjcmV0".to_owned(),
            "secret-token".to_owned(),
            "service-person:secret-token".to_owned(),
        ];
        let text = "Authorization: Bearer c2VjcmV0 token=secret-token joined=service-person:secret-token user service-person@example.invalid";
        let safe = redact(text, &secrets);
        assert!(!safe.contains("c2VjcmV0"));
        assert!(!safe.contains("secret-token"));
        assert!(!safe.contains("service-person:secret-token"));
        assert!(safe.contains("service-person@example.invalid"));
        assert!(safe.contains("[redacted]"));
    }

    #[test]
    fn a_slow_service_hits_the_request_timeout() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0_u8; 512];
                let _ = stream.read(&mut buffer);
                std::thread::sleep(Duration::from_millis(500));
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            }
        });
        let resolved = Resolved {
            url: Url::parse(&format!("http://{address}/generate-commit")).unwrap(),
            encoded: "encoded".to_owned(),
            secrets: vec!["encoded".to_owned()],
        };
        let outcome = crate::async_run::run_future(post(
            resolved,
            "prompt".to_owned(),
            Duration::from_millis(80),
            Labels {
                setting: "project.commit_message",
                noun: "commit message",
            },
        ));
        let error = outcome.unwrap_err();
        assert!(error.contains("timed out"), "{error}");
    }
}

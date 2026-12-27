//! Attachment insights for the work prompt: bounded OCR of at most three
//! image/video attachments from the configured Jira site.

use kontor_jira::{JiraReadError, JiraReadFailure, JiraReadOnly};
use serde_json::Value;

use crate::screen::SecretSet;

use super::ocr::{OcrOutcome, extract_image_text};

const MAX_ANALYZED_ATTACHMENTS: usize = 3;
const MAX_ATTACHMENT_BYTES: usize = 5_000_000;
const MAX_EXTRACTED_TEXT_CHARS: usize = 500;

struct Attachment {
    filename: String,
    mime_type: String,
    content_url: String,
    size_bytes: Option<i64>,
}

pub(crate) async fn build_attachment_insights(
    client: &JiraReadOnly,
    payload: &Value,
    secrets: &SecretSet,
) -> String {
    let attachments = extract_attachments(payload);
    if attachments.is_empty() {
        return "None".to_owned();
    }
    let mut lines = Vec::new();
    for attachment in attachments.iter().take(MAX_ANALYZED_ATTACHMENTS) {
        lines.push(format!(
            "- {}",
            summarize_attachment(client, attachment, secrets).await
        ));
    }
    let remaining = attachments.len().saturating_sub(MAX_ANALYZED_ATTACHMENTS);
    if remaining > 0 {
        let noun = if remaining == 1 {
            "attachment"
        } else {
            "attachments"
        };
        lines.push(format!(
            "- {remaining} additional media {noun} were not analyzed."
        ));
    }
    lines.join("\n")
}

fn extract_attachments(payload: &Value) -> Vec<Attachment> {
    let Some(raw) = payload
        .get("fields")
        .and_then(|fields| fields.get("attachment"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut attachments = Vec::new();
    for item in raw {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(filename) = object.get("filename").and_then(Value::as_str) else {
            continue;
        };
        let Some(mime_type) = object.get("mimeType").and_then(Value::as_str) else {
            continue;
        };
        if !(mime_type.starts_with("image/") || mime_type.starts_with("video/")) {
            continue;
        }
        let Some(content_url) = object
            .get("content")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
        else {
            continue;
        };
        let size_bytes = object.get("size").and_then(Value::as_i64).or_else(|| {
            object
                .get("size")
                .and_then(Value::as_u64)
                .and_then(|size| i64::try_from(size).ok())
        });
        attachments.push(Attachment {
            filename: filename.to_owned(),
            mime_type: mime_type.to_owned(),
            content_url: content_url.to_owned(),
            size_bytes,
        });
    }
    attachments
}

async fn summarize_attachment(
    client: &JiraReadOnly,
    attachment: &Attachment,
    secrets: &SecretSet,
) -> String {
    let filename = secrets.line(&attachment.filename);
    if attachment.mime_type.starts_with("video/") {
        return format!("{filename}: video was not analyzed");
    }
    if let Some(size) = attachment.size_bytes
        && size > MAX_ATTACHMENT_BYTES as i64
    {
        let size_mb = size as f64 / 1_000_000.0;
        return format!("{filename}: skipped analysis because the file is {size_mb:.1} MB");
    }
    let content = match client
        .attachment_bytes(&attachment.content_url, MAX_ATTACHMENT_BYTES)
        .await
    {
        Ok(content) => content,
        Err(error) => {
            if error.failure == JiraReadFailure::Oversized {
                return format!(
                    "{filename}: skipped analysis because the file is larger than 5.0 MB"
                );
            }
            let reason = failure_reason(&error);
            return format!("{filename}: unable to download media for analysis ({reason})");
        }
    };
    match extract_image_text(&content) {
        #[cfg(not(target_os = "macos"))]
        OcrOutcome::Unavailable => {
            format!("{filename}: OCR is unavailable on this machine")
        }
        OcrOutcome::Failed(description) => {
            format!("{filename}: OCR failed ({})", secrets.line(&description))
        }
        OcrOutcome::Lines(lines) => {
            let text_lines: Vec<&str> = lines
                .iter()
                .map(|line| line.trim())
                .filter(|line| !line.is_empty())
                .collect();
            if text_lines.is_empty() {
                return format!("{filename}: no readable text detected in media");
            }
            let combined = text_lines.join(" ");
            let normalized = combined.split_whitespace().collect::<Vec<_>>().join(" ");
            let bounded = bound_text(&normalized, MAX_EXTRACTED_TEXT_CHARS);
            format!("{filename}: OCR extracted: \"{}\"", secrets.line(&bounded))
        }
    }
}

fn bound_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let shortened: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{}...", shortened.trim_end())
}

fn failure_reason(error: &JiraReadError) -> String {
    let status = error.status;
    match error.failure {
        JiraReadFailure::Permission
        | JiraReadFailure::Rejected
        | JiraReadFailure::NotFound
        | JiraReadFailure::RateLimited => match status {
            Some(code) => format!("http {code}"),
            None => error.detail().to_owned(),
        },
        JiraReadFailure::Timeout => "timeout".to_owned(),
        JiraReadFailure::Transport => match status {
            Some(code) => format!("http {code}"),
            None => "network error".to_owned(),
        },
        JiraReadFailure::Malformed => "invalid response".to_owned(),
        JiraReadFailure::Oversized => "oversized".to_owned(),
        JiraReadFailure::Credential => "missing authentication".to_owned(),
        JiraReadFailure::Configuration => error.detail().to_owned(),
        JiraReadFailure::Bounded => error.detail().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::bound_text;

    #[test]
    fn extracted_text_is_bounded_to_five_hundred_characters() {
        let long = "é".repeat(600);
        let bounded = bound_text(&long, 500);
        assert_eq!(bounded.chars().count(), 500);
        assert!(bounded.ends_with("..."));
        assert_eq!(bound_text("short", 500), "short");
    }
}

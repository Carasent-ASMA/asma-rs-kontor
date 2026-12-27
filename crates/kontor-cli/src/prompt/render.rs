//! Render the model input for a Jira work-start prompt.

use std::collections::BTreeSet;

use kontor_jira::JiraReadOnly;
use serde_json::Value;

use crate::screen::SecretSet;
use crate::work_settings::WorkPromptSettings;

use super::attachments::build_attachment_insights;
use super::design::build_design_section;
use super::sanitize::{
    format_payload, ignored_key_names, sanitize_payload_with_report, sanitize_value,
};

pub(crate) const DEFAULT_WORK_PROMPT_TEMPLATE: &str = "You are creating a concise but implementation-ready kickoff prompt for an AI coding agent.
Use the Jira issue data below to write the best possible prompt for starting work in this codebase.

Requirements for the generated prompt:
- State the goal clearly.
- Mention relevant acceptance criteria, constraints, dependencies, and risks when present in the Jira data.
- Include concrete implementation guidance only when the Jira data supports it.
- If some details are missing, state the assumptions briefly.
- Return plain prompt text only. Do not wrap in markdown fences. Do not add commentary before or after the prompt.

Issue key: {{ISSUE_KEY}}
Issue URL: {{ISSUE_URL}}
Issue type: {{ISSUE_TYPE}}
Issue summary: {{ISSUE_SUMMARY}}

Comments:
{{COMMENTS}}

Figma design references and implementation instructions:
{{FIGMA_DESIGNS}}

Attachment insights from Jira images and videos:
{{ATTACHMENT_INSIGHTS}}

Sanitized Jira issue payload in compact JSON format:
{{ISSUE_PAYLOAD}}
";

#[derive(Debug, Clone)]
pub(crate) struct ResolvedIssue {
    pub key: String,
    pub summary: String,
    pub issue_type: String,
}

pub(crate) struct RenderedPrompt {
    pub input: String,
    pub ignored_keys: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn render(
    client: &JiraReadOnly,
    site: Option<&str>,
    issue: &ResolvedIssue,
    payload: &Value,
    settings: &WorkPromptSettings,
    template: &str,
    appended: &[String],
    secrets: &SecretSet,
) -> RenderedPrompt {
    let issue_key = secrets.line(&issue.key);
    let issue_url = build_issue_url(site, &issue.key);
    let issue_type = secrets.line(&issue.issue_type);
    let summary = secrets.line(&issue.summary);
    let comments = secrets.screen(&build_comment_section(payload, secrets));
    let designs = secrets.screen(&build_design_section(payload, settings, secrets));
    let attachments = secrets.screen(&build_attachment_insights(client, payload, secrets).await);
    let (sanitized, ignored) = sanitize_payload_with_report(payload, &settings.leave_out);
    let payload_text = secrets.redact(&format_payload(&sanitized));
    let replacements = [
        ("ISSUE_KEY", issue_key.as_str()),
        ("ISSUE_URL", issue_url.as_str()),
        ("ISSUE_TYPE", issue_type.as_str()),
        ("ISSUE_SUMMARY", summary.as_str()),
        ("COMMENTS", comments.as_str()),
        ("FIGMA_DESIGNS", designs.as_str()),
        ("ATTACHMENT_INSIGHTS", attachments.as_str()),
        ("ISSUE_PAYLOAD", payload_text.as_str()),
        ("ISSUE_TOON", payload_text.as_str()),
        ("ISSUE_JSON", payload_text.as_str()),
    ];
    let mut rendered = render_template(template, &replacements);
    let extra = render_appended_context(appended);
    if !extra.is_empty() {
        rendered = format!("{}\n\n{}", rendered.trim_end(), extra);
    }
    let ignored_keys = ignored_key_names(&ignored);
    RenderedPrompt {
        input: secrets.screen(&rendered),
        ignored_keys,
    }
}

fn build_issue_url(site: Option<&str>, key: &str) -> String {
    let Some(base) = site
        .map(str::trim)
        .map(|site| site.trim_end_matches('/'))
        .filter(|site| !site.is_empty())
    else {
        return key.to_owned();
    };
    format!("{base}/browse/{key}")
}

/// Single-pass placeholder replacement: replacement values are data and are
/// never scanned for further placeholders.
fn render_template(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after_open[..end];
        if let Some((_, value)) = replacements.iter().find(|(key, _)| *key == name) {
            out.push_str(value);
        } else {
            out.push_str("{{");
            out.push_str(name);
            out.push_str("}}");
        }
        rest = &after_open[end + 2..];
    }
    out.push_str(rest);
    out
}

fn render_appended_context(appended: &[String]) -> String {
    let cleaned: Vec<&str> = appended
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    let mut lines = vec!["Additional user context:".to_owned()];
    for item in cleaned {
        lines.push(format!("- {item}"));
    }
    lines.join("\n")
}

fn build_comment_section(payload: &Value, secrets: &SecretSet) -> String {
    let Some(comments) = payload
        .get("fields")
        .and_then(|fields| fields.get("comment"))
        .and_then(|comment| comment.get("comments"))
        .and_then(Value::as_array)
    else {
        return "None".to_owned();
    };
    let mut lines = Vec::new();
    let empty: BTreeSet<String> = BTreeSet::new();
    for item in comments {
        let Some(body) = item.as_object().and_then(|object| object.get("body")) else {
            continue;
        };
        if body.is_null() {
            continue;
        }
        let path = ["fields", "comment", "comments", "[]", "body"]
            .iter()
            .map(|segment| (*segment).to_owned())
            .collect::<Vec<_>>();
        let mut ignored = BTreeSet::new();
        if let Some(Value::String(text)) = sanitize_value(body, &path, &empty, &mut ignored)
            && !text.is_empty()
        {
            let line = secrets.screen(&text);
            if !line.trim().is_empty() {
                lines.push(format!("- {}", line.trim()));
            }
        }
    }
    if lines.is_empty() {
        "None".to_owned()
    } else {
        lines.join("\n")
    }
}

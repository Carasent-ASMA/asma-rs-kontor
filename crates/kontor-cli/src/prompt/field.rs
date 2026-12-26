//! `--write-field`: guarded ADF write of the generated prompt with read-back.

use kontor_jira::JiraReadOnly;
use serde_json::{Value, json};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::jira::common::{update_answer_is_unclear, update_failure};
use crate::work_settings::WorkPromptSettings;

pub(crate) enum FieldOutcome {
    Written,
    Interrupted(String),
    Failed(String),
}

pub(crate) fn write_field(
    client: &JiraReadOnly,
    key: &str,
    settings: &WorkPromptSettings,
    generated: &str,
    force: bool,
) -> FieldOutcome {
    let Some(field) = settings
        .field
        .as_deref()
        .map(str::trim)
        .filter(|field| !field.is_empty())
    else {
        return FieldOutcome::Failed("project.work_prompt.field is not configured".to_owned());
    };
    if field
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return FieldOutcome::Failed("project.work_prompt.field is invalid".to_owned());
    }
    let title = settings.field_title.as_str();
    let current = match read_field(client, key, field) {
        ReadOutcome::Value(value) => value,
        ReadOutcome::Interrupted => {
            return FieldOutcome::Interrupted("Prompt generation interrupted".to_owned());
        }
        ReadOutcome::Failed(reason) => return FieldOutcome::Failed(reason),
    };
    if !field_is_empty(&current) && !has_top_heading(&current, title) && !force {
        return FieldOutcome::Failed(format!(
            "refusing to overwrite field {field}: existing content does not start with the heading marker \"{title}\" that this command recognises; run `kontor prompt --write-field --force` to replace it"
        ));
    }
    let document = build_adf_document(generated, title);
    let fields = json!({ field: document });
    let unclear = match run_future(run_future_interruptible(
        client.update_issue_fields(key, &fields),
    )) {
        Err(Interrupted) => {
            return FieldOutcome::Interrupted(format!(
                "Prompt generation interrupted after the field update was sent; field {field} is unverified; check field {field} on {key} with: kontor jira search --query {key}"
            ));
        }
        Ok(Ok(())) => None,
        Ok(Err(error)) if update_answer_is_unclear(&error) => {
            let failure = update_failure(&error);
            Some(format!("{}: {}", failure.reason, failure.details))
        }
        Ok(Err(error)) => {
            return FieldOutcome::Failed(format!(
                "Jira integration failed while updating field {field}: {}{}",
                error.detail(),
                error
                    .server_reason()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ));
        }
    };
    let observed = match read_field(client, key, field) {
        ReadOutcome::Value(value) => value,
        ReadOutcome::Interrupted => {
            return FieldOutcome::Interrupted(format!(
                "Prompt generation interrupted while reading back after the field update was sent; field {field} is unverified; check field {field} on {key} with: kontor jira search --query {key}"
            ));
        }
        ReadOutcome::Failed(reason) => {
            let message = match &unclear {
                Some(detail) => format!(
                    "field {field} unverified: write answer was unclear ({detail}); read back failed ({reason}); check field {field} on {key} with: kontor jira search --query {key} before retrying"
                ),
                None => format!(
                    "field {field} verification read failed after the write: write unverified ({reason}); check field {field} on {key} with: kontor jira search --query {key} before retrying"
                ),
            };
            return FieldOutcome::Failed(message);
        }
    };
    if observed == document {
        if let Some(detail) = &unclear {
            return FieldOutcome::Failed(format!(
                "field {field} unverified: write answer was unclear ({detail}); read-back showed the written start text (heading \"{title}\" and generated content match); check field {field} on {key} with: kontor jira search --query {key} before retrying"
            ));
        }
        return FieldOutcome::Written;
    }
    let message = match &unclear {
        Some(detail) => format!(
            "field {field} unverified: write answer was unclear ({detail}); read-back did not match the written start text; check field {field} on {key} with: kontor jira search --query {key} before retrying"
        ),
        None => format!(
            "field {field} verification failed: write unverified: read-back did not match the written start text; check field {field} on {key} with: kontor jira search --query {key} before retrying"
        ),
    };
    FieldOutcome::Failed(message)
}

enum ReadOutcome {
    Value(Value),
    Interrupted,
    Failed(String),
}

fn read_field(client: &JiraReadOnly, key: &str, field: &str) -> ReadOutcome {
    match run_future(run_future_interruptible(
        client.issue_fields_value(key, field),
    )) {
        Err(Interrupted) => ReadOutcome::Interrupted,
        Ok(Err(error)) => ReadOutcome::Failed(format!(
            "{}{}",
            error.detail(),
            error
                .server_reason()
                .map(|reason| format!(": {reason}"))
                .unwrap_or_default()
        )),
        Ok(Ok(value)) => {
            if !value.is_object() {
                return ReadOutcome::Failed("Jira issue payload was not a JSON object".to_owned());
            }
            let current = value
                .get("fields")
                .and_then(Value::as_object)
                .and_then(|fields| fields.get(field))
                .cloned()
                .unwrap_or(Value::Null);
            ReadOutcome::Value(current)
        }
    }
}

fn field_is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(object) => {
            if object.is_empty() {
                return true;
            }
            is_adf_doc(value)
                && object
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
        }
        _ => false,
    }
}

fn is_adf_doc(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.get("type").and_then(Value::as_str) == Some("doc")
            && object.get("content").is_some_and(Value::is_array)
    })
}

fn has_top_heading(value: &Value, title: &str) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.get("type").and_then(Value::as_str) != Some("doc") {
        return false;
    }
    let Some(content) = object.get("content").and_then(Value::as_array) else {
        return false;
    };
    let Some(first) = content.first() else {
        return false;
    };
    let Some(first) = first.as_object() else {
        return false;
    };
    if first.get("type").and_then(Value::as_str) != Some("heading") {
        return false;
    }
    let mut text = String::new();
    collect_text(first.get("content"), &mut text);
    text == title
}

fn collect_text(value: Option<&Value>, out: &mut String) {
    match value {
        Some(Value::String(text)) => out.push_str(text),
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                } else {
                    collect_text(item.get("content"), out);
                }
            }
        }
        Some(Value::Object(object)) => {
            if let Some(text) = object.get("text").and_then(Value::as_str) {
                out.push_str(text);
            } else {
                collect_text(object.get("content"), out);
            }
        }
        _ => {}
    }
}

pub(crate) fn build_adf_document(text: &str, title: &str) -> Value {
    let mut content = vec![json!({
        "type": "heading",
        "attrs": {"level": 3},
        "content": [{"type": "text", "text": title}],
    })];
    for paragraph in text.split("\n\n") {
        let stripped = paragraph.trim_matches('\n');
        if stripped.is_empty() {
            continue;
        }
        let lines: Vec<&str> = stripped.split('\n').collect();
        let mut nodes = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if !line.is_empty() {
                nodes.push(json!({"type": "text", "text": line}));
            }
            if index + 1 < lines.len() {
                nodes.push(json!({"type": "hardBreak"}));
            }
        }
        if !nodes.is_empty() {
            content.push(json!({"type": "paragraph", "content": nodes}));
        }
    }
    json!({"type": "doc", "version": 1, "content": content})
}

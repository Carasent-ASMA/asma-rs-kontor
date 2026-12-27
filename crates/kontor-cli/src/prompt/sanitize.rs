//! Jira payload sanitization and compact JSON encoding for the work prompt.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::design::is_figma_design_reference_list;

fn is_noise_key(key: &str) -> bool {
    matches!(key, "avatarUrls" | "expand" | "iconUrl" | "self")
}

fn is_generic_ignored_field_key(key: &str) -> bool {
    matches!(
        key,
        "issuelinks"
            | "key"
            | "aggregateprogress"
            | "aggregatetimeestimate"
            | "aggregatetimespent"
            | "assignee"
            | "avatarId"
            | "created"
            | "creator"
            | "attachment"
            | "entityId"
            | "fixVersions"
            | "hierarchyLevel"
            | "id"
            | "issuerestriction"
            | "labels"
            | "lastViewed"
            | "priority"
            | "progress"
            | "project"
            | "reporter"
            | "sdPublic"
            | "startAt"
            | "status"
            | "statusCategory"
            | "statuscategorychangedate"
            | "subtask"
            | "timeestimate"
            | "timetracking"
            | "timespent"
            | "total"
            | "updated"
            | "updateAuthor"
            | "votes"
            | "watches"
            | "worklog"
            | "workratio"
    )
}

fn is_adf_document(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.get("type").and_then(Value::as_str) == Some("doc")
            && object.get("content").is_some_and(Value::is_array)
    })
}

fn adf_to_text(value: &Value) -> String {
    let mut parts = String::new();
    collect_adf_text(value, &mut parts);
    let mut normalized = String::with_capacity(parts.len());
    let mut newline_run = 0usize;
    for character in parts.chars() {
        if character == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                normalized.push(character);
            }
        } else {
            newline_run = 0;
            normalized.push(character);
        }
    }
    normalized.trim().to_owned()
}

fn collect_adf_text(node: &Value, parts: &mut String) {
    if let Some(object) = node.as_object() {
        let node_type = object.get("type").and_then(Value::as_str);
        if node_type == Some("text")
            && let Some(text) = object.get("text").and_then(Value::as_str)
        {
            parts.push_str(text);
            return;
        }
        if node_type == Some("hardBreak") {
            parts.push('\n');
            return;
        }
        if let Some(content) = object.get("content").and_then(Value::as_array) {
            for item in content {
                collect_adf_text(item, parts);
            }
            if matches!(
                node_type,
                Some(
                    "bulletList"
                        | "doc"
                        | "heading"
                        | "listItem"
                        | "orderedList"
                        | "paragraph"
                        | "tableRow"
                )
            ) {
                parts.push('\n');
            }
        }
    } else if let Some(items) = node.as_array() {
        for item in items {
            collect_adf_text(item, parts);
        }
    }
}

fn compact_jira_object(value: &Map<String, Value>) -> Map<String, Value> {
    if value.contains_key("displayName") {
        return pick_present(value, &["displayName", "active", "emailAddress"]);
    }
    if value.contains_key("value")
        && value
            .keys()
            .all(|key| matches!(key.as_str(), "self" | "value" | "id" | "disabled"))
    {
        return pick_present(value, &["value"]);
    }
    if value.contains_key("name")
        && value.keys().all(|key| {
            matches!(
                key.as_str(),
                "avatarId"
                    | "description"
                    | "iconUrl"
                    | "id"
                    | "name"
                    | "self"
                    | "subtask"
                    | "entityId"
                    | "hierarchyLevel"
            )
        })
    {
        return pick_present(value, &["name", "description"]);
    }
    if value.contains_key("key") && value.contains_key("summary") {
        return pick_present(
            value,
            &["key", "summary", "status", "issuetype", "priority"],
        );
    }
    if value.contains_key("name") && value.contains_key("statusCategory") {
        return pick_present(value, &["name", "description"]);
    }
    value.clone()
}

fn pick_present(source: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    let mut result = Map::new();
    for key in keys {
        if let Some(value) = source.get(*key) {
            result.insert((*key).to_owned(), value.clone());
        }
    }
    result
}

fn path_to_string(path: &[String]) -> String {
    let mut result = String::new();
    for segment in path {
        if segment == "[]" {
            result.push_str("[]");
        } else if result.is_empty() {
            result.push_str(segment);
        } else {
            result.push('.');
            result.push_str(segment);
        }
    }
    result
}

fn should_omit_key(
    key: &str,
    value: &Value,
    path: &[String],
    leave_out: &BTreeSet<String>,
) -> bool {
    if is_noise_key(key) || is_generic_ignored_field_key(key) || leave_out.contains(key) {
        return true;
    }
    if path.len() == 1 && path[0] == "fields" {
        if is_figma_design_reference_list(value) {
            return true;
        }
        if matches!(key, "comment" | "summary" | "issuetype") {
            return true;
        }
    }
    if path.len() >= 2
        && path[path.len() - 2] == "comments"
        && path[path.len() - 1] == "[]"
        && matches!(key, "author" | "created" | "id")
    {
        return true;
    }
    let lowered = key.to_ascii_lowercase();
    if lowered.ends_with("url") || lowered.ends_with("urls") {
        return true;
    }
    if value.as_str().is_some_and(|text| text.trim().is_empty()) {
        return true;
    }
    if value.as_object().is_some_and(Map::is_empty) {
        return true;
    }
    if value.as_array().is_some_and(Vec::is_empty) {
        return true;
    }
    false
}

pub(super) fn sanitize_value(
    value: &Value,
    path: &[String],
    leave_out: &BTreeSet<String>,
    ignored: &mut BTreeSet<String>,
) -> Option<Value> {
    if value.is_null() {
        return None;
    }
    if let Some(object) = value.as_object() {
        if is_adf_document(value) {
            let text = adf_to_text(value);
            return (!text.is_empty()).then_some(Value::String(text));
        }
        let compacted = compact_jira_object(object);
        let mut sanitized = Map::new();
        for (key, item) in compacted {
            let mut key_path = path.to_vec();
            key_path.push(key.clone());
            let key_path_string = path_to_string(&key_path);
            if should_omit_key(&key, &item, path, leave_out) {
                ignored.insert(key_path_string);
                continue;
            }
            if let Some(cleaned) = sanitize_value(&item, &key_path, leave_out, ignored) {
                sanitized.insert(key, cleaned);
            } else {
                ignored.insert(key_path_string);
            }
        }
        return (!sanitized.is_empty()).then_some(Value::Object(sanitized));
    }
    if let Some(items) = value.as_array() {
        let mut path = path.to_vec();
        path.push("[]".to_owned());
        let mut sanitized = Vec::new();
        for item in items {
            if let Some(cleaned) = sanitize_value(item, &path, leave_out, ignored) {
                sanitized.push(cleaned);
            }
        }
        return (!sanitized.is_empty()).then_some(Value::Array(sanitized));
    }
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        return (!trimmed.is_empty()).then(|| Value::String(trimmed.to_owned()));
    }
    if value.is_boolean() || value.is_number() {
        return Some(value.clone());
    }
    Some(value.clone())
}

pub(crate) fn sanitize_payload_with_report(
    payload: &Value,
    leave_out: &BTreeSet<String>,
) -> (Value, BTreeSet<String>) {
    let mut ignored = BTreeSet::new();
    let sanitized = sanitize_value(payload, &[], leave_out, &mut ignored);
    let result = match sanitized {
        Some(Value::Object(object)) => Value::Object(object),
        _ => Value::Object(Map::new()),
    };
    (result, ignored)
}

pub(crate) fn format_payload(payload: &Value) -> String {
    serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned())
}

pub(crate) fn ignored_key_names(paths: &BTreeSet<String>) -> Vec<String> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    for path in paths {
        let last = path.rsplit('.').next().unwrap_or(path);
        names.insert(last.replace("[]", ""));
    }
    names.into_iter().collect()
}

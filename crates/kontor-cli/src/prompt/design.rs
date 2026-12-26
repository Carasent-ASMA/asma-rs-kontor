//! Linked Jira design references for the work prompt.

use std::collections::HashSet;

use serde_json::Value;

use crate::screen::SecretSet;
use crate::work_settings::WorkPromptSettings;

struct DesignReference {
    display_name: String,
    url: String,
    field_path: String,
    node_id: Option<String>,
}

pub(super) fn is_figma_design_reference_list(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| parse_design_reference(item, "fields.unknown").is_some())
    })
}

fn collect_design_references(payload: &Value) -> Vec<DesignReference> {
    let Some(fields) = payload
        .as_object()
        .and_then(|value| value.get("fields"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut references = Vec::new();
    for (key, value) in fields {
        let field_path = format!("fields.{key}");
        let Some(items) = value.as_array() else {
            continue;
        };
        for item in items {
            if let Some(reference) = parse_design_reference(item, &field_path) {
                references.push(reference);
            }
        }
    }
    references
}

fn parse_design_reference(value: &Value, field_path: &str) -> Option<DesignReference> {
    let object = value.as_object()?;
    let ari = object.get("ari").and_then(Value::as_str)?;
    let display_name = object.get("displayName").and_then(Value::as_str)?;
    let url = object.get("url").and_then(Value::as_str)?;
    if !ari.starts_with("ari:cloud:graph::design/") {
        return None;
    }
    if !url.to_ascii_lowercase().contains("figma.com/") {
        return None;
    }
    Some(DesignReference {
        display_name: display_name.trim().to_owned(),
        url: url.trim().to_owned(),
        field_path: field_path.to_owned(),
        node_id: reqwest::Url::parse(url).ok().and_then(|parsed| {
            parsed.query_pairs().find_map(|(key, value)| {
                if key != "node-id" {
                    return None;
                }
                let node = value.trim();
                (!node.is_empty()).then(|| node.to_owned())
            })
        }),
    })
}

pub(super) fn build_design_section(
    payload: &Value,
    settings: &WorkPromptSettings,
    secrets: &SecretSet,
) -> String {
    let references = collect_design_references(payload);
    if references.is_empty() {
        return "None".to_owned();
    }
    let mut lines = Vec::new();
    if let Some(note) = &settings.design_note {
        lines.push(secrets.redact(note));
    }
    lines.push("Linked Jira designs:".to_owned());
    let mut seen = HashSet::new();
    for reference in references {
        let node_suffix = reference
            .node_id
            .as_deref()
            .map(|node| format!(" | node-id: {}", secrets.line(node)))
            .unwrap_or_default();
        let line = format!(
            "- {} | {}{} | field: {}",
            secrets.line(&reference.display_name),
            secrets.line(&reference.url),
            node_suffix,
            secrets.line(&reference.field_path)
        );
        if seen.insert(line.clone()) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

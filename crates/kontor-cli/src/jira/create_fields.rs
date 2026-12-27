//! Field building and read-back verification for `kontor jira create`.

use kontor_jira::markdown::{canonical_adf_hash, markdown_to_adf};
use serde_json::{Map, Value, json};

use super::client::{casefold, normalize_issue_key, tracker_project_key};
use super::config::TrackerSettings;
use super::create::CreateOptions;
use super::site::SiteConfig;

#[allow(clippy::too_many_arguments)]
pub(super) fn build_fields(
    tracker: &TrackerSettings,
    site: &SiteConfig,
    options: &CreateOptions,
    description: &str,
    issue_type: String,
    labels: &[String],
    acceptance: Option<&str>,
    repro: Option<&str>,
    assignee_account: Option<&str>,
) -> Result<Value, String> {
    let project_key = tracker_project_key(tracker)?;
    let mut fields = Map::new();
    fields.insert("project".to_owned(), json!({"key": project_key}));
    let product_field = site.field_id("product")?.to_owned();
    let product_id = match &options.product {
        Some(raw) => site
            .option_id("product", raw)
            .ok_or_else(|| unknown_select("Product", "product", raw, site))?
            .to_owned(),
        None => site.default_product_option_id()?.to_owned(),
    };
    fields.insert(product_field, json!({"id": product_id}));
    fields.insert("summary".to_owned(), json!(options.summary));
    fields.insert(
        "description".to_owned(),
        rich_field("Description", description)?,
    );
    fields.insert("issuetype".to_owned(), json!({"name": issue_type}));
    if !labels.is_empty() {
        fields.insert("labels".to_owned(), json!(labels));
    }
    if let Some(parent) = &options.parent {
        fields.insert(
            "parent".to_owned(),
            json!({"key": normalize_issue_key(parent)}),
        );
    }
    if let Some(account) = assignee_account {
        fields.insert("assignee".to_owned(), json!({"accountId": account}));
    }
    match acceptance {
        Some(text) => {
            fields.insert(
                site.field_id("acceptance_criteria")?.to_owned(),
                rich_field("Acceptance Criteria", text)?,
            );
        }
        None if issue_type == "User Story" => {
            return Err("Acceptance Criteria is required for a User Story".to_owned());
        }
        None => {}
    }
    match repro {
        Some(text) => {
            fields.insert(
                site.field_id("repro_steps")?.to_owned(),
                rich_field("Repro steps", text)?,
            );
        }
        None if issue_type == "Bug" => {
            return Err("Repro steps is required for a Bug".to_owned());
        }
        None => {}
    }
    if let Some(raw) = &options.service {
        let id = site
            .option_id("service_name", raw)
            .ok_or_else(|| unknown_select("Service name", "service_name", raw, site))?;
        fields.insert(site.field_id("service_name")?.to_owned(), json!({"id": id}));
    }
    if let Some(raw) = &options.severity {
        let id = site
            .option_id("severity", raw)
            .ok_or_else(|| unknown_select("Severity", "severity", raw, site))?;
        fields.insert(site.field_id("severity")?.to_owned(), json!({"id": id}));
    }
    Ok(Value::Object(fields))
}

fn rich_field(name: &str, markdown: &str) -> Result<Value, String> {
    markdown_to_adf(markdown).map_err(|problem| format!("{name}: {problem}"))
}

fn unknown_select(label: &str, field: &str, raw: &str, site: &SiteConfig) -> String {
    let accepted = site.valid_labels(field).join(", ");
    format!("unknown {label} '{}' — accepted: {accepted}", raw.trim())
}

pub(super) fn verify_fields(sent: &Value) -> Vec<String> {
    let mut names: Vec<String> = sent
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names.dedup();
    names
}

pub(super) fn check_readback(
    site: &SiteConfig,
    sent: &Value,
    observed: &Value,
) -> Result<(), String> {
    let Some(root) = observed.as_object() else {
        return Err("Jira issue payload was not a JSON object".to_owned());
    };
    let Some(fields) = root.get("fields").and_then(Value::as_object) else {
        return Err("Jira issue payload had no fields object".to_owned());
    };
    let sent = sent
        .as_object()
        .ok_or_else(|| "invalid sent fields".to_owned())?;
    let mut different = Vec::new();
    if sent.contains_key("project")
        && nested(fields, "project", "key").and_then(Value::as_str)
            != nested(sent, "project", "key").and_then(Value::as_str)
    {
        different.push("project");
    }
    if sent.contains_key("summary") {
        let wanted = sent.get("summary").and_then(Value::as_str).map(str::trim);
        let got = fields.get("summary").and_then(Value::as_str).map(str::trim);
        if wanted.is_none() || got != wanted {
            different.push("summary");
        }
    }
    if sent.contains_key("issuetype") {
        let wanted = nested(sent, "issuetype", "name")
            .and_then(Value::as_str)
            .map(casefold);
        let got = nested(fields, "issuetype", "name")
            .and_then(Value::as_str)
            .map(casefold);
        if wanted.is_none() || got != wanted {
            different.push("issuetype");
        }
    }
    if sent.contains_key("labels") {
        let expected = sent.get("labels").and_then(Value::as_array);
        let got: Vec<&str> = fields
            .get("labels")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let matches = expected.is_some_and(|items| {
            items
                .iter()
                .all(|label| label.as_str().is_some_and(|label| got.contains(&label)))
        });
        if !matches {
            different.push("labels");
        }
    }
    if sent.contains_key("parent")
        && nested(fields, "parent", "key").and_then(Value::as_str)
            != nested(sent, "parent", "key").and_then(Value::as_str)
    {
        different.push("parent");
    }
    if sent.contains_key("assignee")
        && nested(fields, "assignee", "accountId").and_then(Value::as_str)
            != nested(sent, "assignee", "accountId").and_then(Value::as_str)
    {
        different.push("assignee");
    }
    if let Some(description) = sent.get("description") {
        let observed_description = fields.get("description").cloned().unwrap_or(Value::Null);
        if canonical_adf_hash(description) != canonical_adf_hash(&observed_description) {
            different.push("description");
        }
    }
    for key in ["acceptance_criteria", "repro_steps"] {
        if let Ok(field) = site.field_id(key)
            && let Some(expected) = sent.get(field)
        {
            let actual = fields.get(field).cloned().unwrap_or(Value::Null);
            if canonical_adf_hash(expected) != canonical_adf_hash(&actual) {
                different.push(if key == "acceptance_criteria" {
                    "acceptance_criteria"
                } else {
                    "repro_steps"
                });
            }
        }
    }
    for key in ["product", "service_name", "severity"] {
        if let Ok(field) = site.field_id(key)
            && let Some(expected) = sent.get(field)
            && id_string(fields.get(field)) != id_string(Some(expected))
        {
            different.push(key);
        }
    }
    if different.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Jira read back different fields: {}",
            different.join(", ")
        ))
    }
}

fn nested<'a>(map: &'a Map<String, Value>, first: &str, second: &str) -> Option<&'a Value> {
    map.get(first)
        .and_then(Value::as_object)
        .and_then(|object| object.get(second))
}

fn id_string(value: Option<&Value>) -> Option<String> {
    value.and_then(id_string_value)
}

fn id_string_value(value: &Value) -> Option<String> {
    value.get("id").and_then(|id| {
        id.as_str()
            .map(ToOwned::to_owned)
            .or_else(|| id.as_u64().map(|n| n.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::jira::site::{SiteConfig, SiteField};

    fn site() -> SiteConfig {
        let field = |id: &str, option: Option<(&str, &str)>| {
            let mut options = BTreeMap::new();
            if let Some((name, value)) = option {
                options.insert(name.to_owned(), value.to_owned());
            }
            SiteField {
                field_id: id.to_owned(),
                options,
                names: BTreeMap::new(),
            }
        };
        SiteConfig {
            fields: BTreeMap::from([
                ("summary".to_owned(), field("summary", None)),
                ("description".to_owned(), field("description", None)),
                (
                    "acceptance_criteria".to_owned(),
                    field("customfield_10220", None),
                ),
                ("repro_steps".to_owned(), field("customfield_10225", None)),
                (
                    "product".to_owned(),
                    field("customfield_10251", Some(("both", "10459"))),
                ),
                (
                    "service_name".to_owned(),
                    field("customfield_10310", Some(("shell", "10486"))),
                ),
                (
                    "severity".to_owned(),
                    field("customfield_10227", Some(("high", "10300"))),
                ),
            ]),
            issue_types: BTreeMap::new(),
            defaults: BTreeMap::from([("product".to_owned(), "Both".to_owned())]),
        }
    }

    fn sent() -> Value {
        json!({
            "project": {"key": "EXM"},
            "summary": "Summary",
            "issuetype": {"name": "Bug"},
            "description": markdown_to_adf("Body").unwrap(),
            "labels": ["b", "a"],
            "parent": {"key": "EXM-1"},
            "assignee": {"accountId": "acct-1"},
            "customfield_10220": markdown_to_adf("AC").unwrap(),
            "customfield_10225": markdown_to_adf("Repro").unwrap(),
            "customfield_10251": {"id": "10459"},
            "customfield_10310": {"id": "10486"},
            "customfield_10227": {"id": "10300"},
        })
    }

    fn observed(fields: Value) -> Value {
        json!({"fields": fields})
    }

    #[test]
    fn readback_accepts_sorted_labels_and_numeric_ids() {
        let mut fields = sent();
        fields["labels"] = json!(["a", "b"]);
        fields["customfield_10251"]["id"] = json!(10459);
        assert_eq!(check_readback(&site(), &sent(), &observed(fields)), Ok(()));
    }

    #[test]
    fn readback_names_each_differing_field() {
        let cases = [
            ("project", "Changed"),
            ("summary", "Changed"),
            ("issuetype", "Changed"),
            ("labels", "Changed"),
            ("parent", "Changed"),
            ("assignee", "Changed"),
            ("description", "Changed"),
            ("customfield_10220", "Changed"),
            ("customfield_10225", "Changed"),
            ("customfield_10251", "Changed"),
            ("customfield_10310", "Changed"),
            ("customfield_10227", "Changed"),
        ];
        let expected = [
            "project",
            "summary",
            "issuetype",
            "labels",
            "parent",
            "assignee",
            "description",
            "acceptance_criteria",
            "repro_steps",
            "product",
            "service_name",
            "severity",
        ];
        for ((field, change), name) in cases.into_iter().zip(expected) {
            let mut fields = sent();
            match field {
                "project" => fields["project"]["key"] = json!(change),
                "summary" => fields["summary"] = json!(change),
                "issuetype" => fields["issuetype"]["name"] = json!(change),
                "labels" => fields["labels"] = json!(["only"]),
                "parent" => fields["parent"]["key"] = json!(change),
                "assignee" => fields["assignee"]["accountId"] = json!(change),
                "description" | "customfield_10220" | "customfield_10225" => {
                    fields[field] = markdown_to_adf(change).unwrap();
                }
                _ => fields[field]["id"] = json!("99999"),
            }
            let error = check_readback(&site(), &sent(), &observed(fields)).unwrap_err();
            assert!(
                error.contains(&format!("Jira read back different fields: {name}")),
                "{field}: {error}"
            );
        }
        let mut fields = sent();
        fields["summary"] = json!("x");
        fields["labels"] = json!([]);
        let error = check_readback(&site(), &sent(), &observed(fields)).unwrap_err();
        assert_eq!(error, "Jira read back different fields: summary, labels");
    }

    #[test]
    fn readback_ignores_unsent_defaults_and_rejects_bad_payloads() {
        let sent = json!({
            "project": {"key": "EXM"},
            "summary": "  Summary  ",
            "issuetype": {"name": "Task"},
            "description": Value::Null,
            "customfield_10251": {"id": "10459"},
        });
        let fields = json!({
            "project": {"key": "EXM"},
            "summary": "Summary",
            "issuetype": {"name": "tAsK"},
            "description": null,
            "customfield_10251": {"id": "10459"},
            "labels": ["automation"],
            "parent": {"key": "EXM-9"},
            "assignee": {"accountId": "default"},
        });
        assert_eq!(check_readback(&site(), &sent, &observed(fields)), Ok(()));
        let mut with_labels = sent.clone();
        with_labels["labels"] = json!(["a"]);
        let mut with_extra = sent.clone();
        with_extra["labels"] = json!(["a", "automation"]);
        let mut extra_fields = with_extra;
        extra_fields["summary"] = json!("Summary");
        extra_fields["issuetype"] = json!({"name": "task"});
        assert_eq!(
            check_readback(&site(), &with_labels, &observed(extra_fields.clone())),
            Ok(())
        );
        extra_fields["labels"] = json!(["automation"]);
        let error = check_readback(&site(), &with_labels, &observed(extra_fields)).unwrap_err();
        assert!(error.contains("labels"), "{error}");
        assert!(
            check_readback(&site(), &sent, &json!([]))
                .unwrap_err()
                .contains("not a JSON object")
        );
        assert!(
            check_readback(&site(), &sent, &json!({}))
                .unwrap_err()
                .contains("no fields object")
        );
    }

    #[test]
    fn readback_still_checks_sent_parent_and_assignee() {
        let sent = sent();
        for (field, value) in [
            ("parent", json!({"key": "EXM-9"})),
            ("assignee", json!({"accountId": "someone"})),
        ] {
            let mut changed = sent.clone();
            changed[field] = value;
            let error = check_readback(&site(), &sent, &observed(changed)).unwrap_err();
            assert!(error.contains(field), "{field}: {error}");
        }
    }

    #[test]
    fn verify_fields_requests_only_sent_fields_once_in_order() {
        let names = verify_fields(&sent());
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(names, unique);
        for expected in [
            "summary",
            "issuetype",
            "description",
            "labels",
            "parent",
            "assignee",
            "customfield_10220",
            "customfield_10225",
            "customfield_10251",
            "customfield_10310",
            "customfield_10227",
        ] {
            assert!(names.iter().any(|name| name == expected), "{expected}");
        }
        let minimal = json!({"project": {"key": "EXM"}, "summary": "S"});
        assert_eq!(verify_fields(&minimal), vec!["project", "summary"]);
    }
}

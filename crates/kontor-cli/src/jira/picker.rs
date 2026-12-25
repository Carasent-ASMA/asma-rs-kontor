//! Picker query construction, response parsing and post-read filtering.

use serde_json::Value;

use super::client::{casefold, looks_like_issue_key, normalize_issue_key};
use super::time::parse_jira_datetime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParentIssue {
    pub key: String,
    pub summary: String,
    pub status_category: String,
    pub open: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PickerIssue {
    pub id: String,
    pub key: String,
    pub summary: String,
    pub created: String,
    pub created_utc: i64,
    pub issue_type: String,
    pub status: String,
    pub status_category: String,
    pub parent: Option<ParentIssue>,
}

impl PickerIssue {
    pub(super) fn epic(&self) -> bool {
        casefold(&self.issue_type) == "epic"
    }

    pub(super) fn open(&self) -> bool {
        casefold(&self.status_category) != "done"
    }

    fn eligible(&self) -> bool {
        self.epic() || self.parent.as_ref().is_none_or(|parent| !parent.open)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickerMode {
    Recent,
    ExactKey,
    Summary,
    NoMatch,
}

#[derive(Debug, Clone)]
pub(crate) struct PickerQuery {
    pub mode: PickerMode,
    pub term: String,
    pub tokens: Vec<String>,
}

pub(crate) struct ParsedPage {
    pub issues: Vec<PickerIssue>,
    pub next_token: Option<String>,
    pub is_last: bool,
}

pub(crate) fn build_picker_query(text: &str) -> PickerQuery {
    let stripped = text.trim();
    if stripped.is_empty() {
        return PickerQuery {
            mode: PickerMode::Recent,
            term: String::new(),
            tokens: Vec::new(),
        };
    }
    let normalized = normalize_issue_key(stripped);
    if looks_like_issue_key(&normalized) {
        return PickerQuery {
            mode: PickerMode::ExactKey,
            term: normalized,
            tokens: Vec::new(),
        };
    }
    let tokens: Vec<String> = stripped
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if tokens.is_empty() {
        return PickerQuery {
            mode: PickerMode::NoMatch,
            term: stripped.to_owned(),
            tokens: Vec::new(),
        };
    }
    PickerQuery {
        mode: PickerMode::Summary,
        term: stripped.to_owned(),
        tokens,
    }
}

pub(crate) fn build_picker_jql(
    query: &PickerQuery,
    project_key: &str,
    issue_class: Option<&str>,
    open_only: bool,
) -> String {
    let mut filters = vec![format!("project = {project_key}")];
    if open_only {
        filters.push("statusCategory != Done".to_owned());
    }
    if issue_class == Some("epic") {
        filters.push("issuetype = Epic".to_owned());
    } else if issue_class == Some("non-epic") {
        filters.push("issuetype != Epic".to_owned());
    }
    if query.mode == PickerMode::ExactKey {
        let escaped = query.term.replace('"', "");
        filters.push(format!("key = \"{escaped}\""));
    } else if !query.tokens.is_empty() {
        let token_filters = query
            .tokens
            .iter()
            .map(|token| format!("summary ~ \"{token}*\""))
            .collect::<Vec<_>>()
            .join(" AND ");
        filters.push(token_filters);
    }
    format!("{} ORDER BY created DESC, key ASC", filters.join(" AND "))
}

pub(crate) fn picker_issue_matches(
    issue: &PickerIssue,
    query: &PickerQuery,
    issue_class: Option<&str>,
    open_only: bool,
    project_key: &str,
) -> bool {
    if !issue.key.starts_with(&format!("{project_key}-")) {
        return false;
    }
    if query.mode == PickerMode::ExactKey {
        if issue.key != query.term || (open_only && !issue.open()) {
            return false;
        }
        return match issue_class {
            Some("epic") => issue.epic(),
            Some("non-epic") => !issue.epic(),
            _ => true,
        };
    }
    if query.mode == PickerMode::Summary {
        let summary = casefold(&issue.summary);
        if !query
            .tokens
            .iter()
            .all(|token| summary.contains(&casefold(token)))
        {
            return false;
        }
    }
    if open_only && !issue.open() {
        return false;
    }
    if issue_class == Some("epic") {
        return issue.epic();
    }
    if issue_class.is_none() || matches!(issue_class, Some("eligible" | "non-epic")) {
        return issue.eligible() && (issue_class != Some("non-epic") || !issue.epic());
    }
    true
}

pub(crate) fn parse_search_page(payload: &Value) -> Result<ParsedPage, (String, String)> {
    let Some(map) = payload.as_object() else {
        return Err((
            "schema mismatch".to_owned(),
            "Jira search payload was not a JSON object".to_owned(),
        ));
    };
    let Some(raw_issues) = map.get("issues").and_then(Value::as_array) else {
        return Err((
            "schema mismatch".to_owned(),
            "Jira search response had no issues list".to_owned(),
        ));
    };
    let next_token = match map.get("nextPageToken") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.is_empty() => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err((
                "schema mismatch".to_owned(),
                "Jira search continuation token was not text".to_owned(),
            ));
        }
    };
    let is_last = match map.get("isLast") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err((
                "schema mismatch".to_owned(),
                "Jira search isLast flag was not a boolean".to_owned(),
            ));
        }
    };
    let mut issues = Vec::with_capacity(raw_issues.len());
    for (index, raw) in raw_issues.iter().enumerate() {
        issues.push(parse_picker_issue(raw, index).map_err(|error| {
            (
                "schema mismatch".to_owned(),
                format!("Jira search returned an invalid issue: {error}"),
            )
        })?);
    }
    Ok(ParsedPage {
        issues,
        next_token,
        is_last,
    })
}

fn parse_picker_issue(payload: &Value, index: usize) -> Result<PickerIssue, String> {
    let Some(issue) = payload.as_object() else {
        return Err(format!("issue {index} is not an object"));
    };
    let Some(key) = issue.get("key").and_then(Value::as_str) else {
        return Err(format!("issue {index} has no string key"));
    };
    if key.trim().is_empty() {
        return Err(format!("issue {index} has no string key"));
    }
    let where_ = format!("issue {}", normalize_issue_key(key));
    let Some(id) = issue.get("id").and_then(Value::as_str) else {
        return Err(format!("{where_} has no string id"));
    };
    if id.is_empty() {
        return Err(format!("{where_} has no string id"));
    }
    let Some(fields) = issue.get("fields").and_then(Value::as_object) else {
        return Err(format!("{where_} has no fields object"));
    };
    let Some(summary) = fields.get("summary").and_then(Value::as_str) else {
        return Err(format!("{where_} has no string summary"));
    };
    let Some(type_name) = fields
        .get("issuetype")
        .and_then(Value::as_object)
        .and_then(|map| map.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    else {
        return Err(format!("{where_} has no string issuetype.name"));
    };
    let (status_name, category_name) = picker_status(fields.get("status"), &where_)?;
    let (created, created_utc) = picker_created(fields.get("created"), &where_)?;
    let parent = picker_parent(fields.get("parent"), &where_)?;
    Ok(PickerIssue {
        id: id.to_owned(),
        key: normalize_issue_key(key),
        summary: summary.to_owned(),
        created,
        created_utc,
        issue_type: type_name.to_owned(),
        status: status_name,
        status_category: category_name,
        parent,
    })
}

fn picker_status(raw: Option<&Value>, where_: &str) -> Result<(String, String), String> {
    let Some(status) = raw.and_then(Value::as_object) else {
        return Err(format!("{where_} has no status object"));
    };
    let Some(name) = status
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    else {
        return Err(format!("{where_} has no string status.name"));
    };
    let Some(category) = status
        .get("statusCategory")
        .and_then(Value::as_object)
        .and_then(|map| map.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    else {
        return Err(format!("{where_} has no string statusCategory.name"));
    };
    Ok((name.to_owned(), category.to_owned()))
}

fn picker_created(raw: Option<&Value>, where_: &str) -> Result<(String, i64), String> {
    let Some(raw) = raw.and_then(Value::as_str) else {
        return Err(format!("{where_} has no string created timestamp"));
    };
    if raw.trim().is_empty() {
        return Err(format!("{where_} has no string created timestamp"));
    }
    match parse_jira_datetime(raw) {
        None => Err(format!("{where_} has an invalid created timestamp")),
        Some(None) => Err(format!(
            "{where_} has a created timestamp without a timezone"
        )),
        Some(Some(micros)) => Ok((raw.to_owned(), micros)),
    }
}

fn picker_parent(raw: Option<&Value>, where_: &str) -> Result<Option<ParentIssue>, String> {
    let Some(value) = raw else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(parent) = value.as_object() else {
        return Err(format!("{where_} has a malformed parent"));
    };
    let Some(key) = parent
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())
    else {
        return Err(format!("{where_} has a malformed parent key"));
    };
    let Some(fields) = parent.get("fields").and_then(Value::as_object) else {
        return Err(format!("{where_} has malformed parent fields"));
    };
    let Some(summary) = fields
        .get("summary")
        .and_then(Value::as_str)
        .filter(|summary| !summary.is_empty())
    else {
        return Err(format!("{where_} has a malformed parent summary"));
    };
    let (_, category) = picker_status(fields.get("status"), &format!("parent of {where_}"))?;
    Ok(Some(ParentIssue {
        key: normalize_issue_key(key),
        summary: summary.to_owned(),
        open: casefold(&category) != "done",
        status_category: category,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(summary: &str) -> PickerIssue {
        PickerIssue {
            id: "1".to_owned(),
            key: "EXM-1".to_owned(),
            summary: summary.to_owned(),
            created: "2026-01-01T00:00:00.000Z".to_owned(),
            created_utc: 0,
            issue_type: "Bug".to_owned(),
            status: "Open".to_owned(),
            status_category: "To Do".to_owned(),
            parent: None,
        }
    }

    #[test]
    fn summary_filter_matches_sharp_s_as_double_s() {
        let item = issue("Große Straße");
        for text in ["strasse", "grosse", "GROSSE STRASSE"] {
            let query = build_picker_query(text);
            assert!(
                picker_issue_matches(&item, &query, None, true, "EXM"),
                "{text}"
            );
        }
    }
}

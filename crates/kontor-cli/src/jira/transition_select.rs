//! Parsing, selecting and completing Jira workflow transitions.

use std::collections::HashSet;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JiraTransition {
    pub id: String,
    pub name: String,
    pub to_status: String,
}

pub(crate) fn parse_transitions(payload: &Value) -> Vec<JiraTransition> {
    let Some(map) = payload.as_object() else {
        return Vec::new();
    };
    let Some(rows) = map.get("transitions").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for raw in rows {
        let Some(row) = raw.as_object() else {
            continue;
        };
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(name) = row.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(to_status) = row
            .get("to")
            .and_then(Value::as_object)
            .and_then(|to| to.get("name"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        results.push(JiraTransition {
            id: id.to_owned(),
            name: name.to_owned(),
            to_status: to_status.to_owned(),
        });
    }
    results
}

pub(crate) fn select_transition(
    transitions: &[JiraTransition],
    query: &str,
) -> Option<JiraTransition> {
    let term = query.trim();
    if term.is_empty() {
        return None;
    }
    if let Some(item) = transitions.iter().find(|item| item.id == term) {
        return Some(item.clone());
    }
    let normalized_term = normalize_transition_value(term);
    let exact: Vec<&JiraTransition> = transitions
        .iter()
        .filter(|item| {
            normalize_transition_value(&item.name) == normalized_term
                || normalize_transition_value(&item.to_status) == normalized_term
        })
        .collect();
    if exact.len() == 1 {
        return Some(exact[0].clone());
    }
    let lowered = term.to_lowercase();
    let partial: Vec<&JiraTransition> = transitions
        .iter()
        .filter(|item| {
            item.name.to_lowercase().contains(&lowered)
                || item.to_status.to_lowercase().contains(&lowered)
        })
        .collect();
    if partial.len() == 1 {
        return Some(partial[0].clone());
    }
    None
}

fn normalize_transition_value(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        .collect()
}

/// Completion filtering with the same candidate values, help, deduplication
/// and substring rule as the present command.
pub(crate) fn completion_candidates(
    transitions: &[JiraTransition],
    incomplete: &str,
) -> Vec<(String, String)> {
    let lowered = incomplete.trim().to_lowercase();
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    for item in transitions {
        if seen.contains(&item.id) {
            continue;
        }
        let searchable = [&item.id, &item.name, &item.to_status];
        if !lowered.is_empty()
            && !searchable
                .iter()
                .any(|value| value.to_lowercase().contains(&lowered))
        {
            continue;
        }
        seen.insert(item.id.clone());
        values.push((
            item.id.clone(),
            format!("{} -> {}", item.name, item.to_status),
        ));
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transition(id: &str, name: &str, status: &str) -> JiraTransition {
        JiraTransition {
            id: id.to_owned(),
            name: name.to_owned(),
            to_status: status.to_owned(),
        }
    }

    #[test]
    fn selection_prefers_id_then_unique_exact_then_unique_partial() {
        let items = vec![
            transition("11", "Start Development", "In Development"),
            transition("12", "Review", "In Review"),
        ];
        assert_eq!(select_transition(&items, "11").unwrap().id, "11");
        assert_eq!(
            select_transition(&items, "in-development").unwrap().id,
            "11"
        );
        assert_eq!(select_transition(&items, "rev").unwrap().id, "12");
        assert!(select_transition(&items, "nowhere").is_none());
    }

    #[test]
    fn two_equally_good_targets_are_never_guessed() {
        let items = vec![
            transition("1", "In Dev", "In Development"),
            transition("2", "In-Dev", "In Development"),
        ];
        assert!(select_transition(&items, "indev").is_none());
        let partials = vec![
            transition("1", "Start", "Doing"),
            transition("2", "Restart", "Doing"),
        ];
        assert!(select_transition(&partials, "start").is_some());
        assert!(select_transition(&partials, "sta").is_none());
    }
}

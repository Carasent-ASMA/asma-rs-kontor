//! Policy-checked branch names derived through `kontor_core::branch`.

use kontor_core::branch::{BranchName, BranchRefusal, BranchType, TrackerKey};

use super::config::BranchSettings;
use super::jira::JiraIssue;

const TYPE_UNKNOWN: &str =
    "branch_type_unknown: the branch type must be one selected by project.branch.types";
const BINDING_MISMATCH: &str =
    "branch_binding_mismatch: the branch key is not a key of the configured tracker project";

/// The invocation-time `--type` choices: configured types in presentation
/// order, then `releases` and `auto`. Completion and validation share this one
/// list so the two cannot drift.
pub(crate) fn cli_branch_types(settings: &BranchSettings) -> Vec<String> {
    let Some(types) = settings.branch_types.as_deref() else {
        return Vec::new();
    };
    let ordered = settings.branch_display_order.as_deref().unwrap_or(types);
    ordered
        .iter()
        .map(|kind| kind.as_str().to_owned())
        .chain(["releases".to_owned(), "auto".to_owned()])
        .collect()
}

/// Validate `--type` at invocation time against the configured CLI choices,
/// exactly as the present command does before its policy check. A configured
/// ordinary type, `releases` and `auto` are accepted here; `releases` and a
/// type excluded from `project.branch.types` still receive the policy refusal.
pub(crate) fn validate_cli_type(
    settings: &BranchSettings,
    branch_type: &str,
) -> Result<(), String> {
    let choices = cli_branch_types(settings);
    if choices.is_empty() || choices.iter().any(|choice| choice == branch_type) {
        return Ok(());
    }
    let shown = choices
        .iter()
        .map(|choice| format!("'{choice}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "Invalid value for '--type': '{branch_type}' is not one of {shown}."
    ))
}

/// Derive `<type>/<KEY>-<slug>` for a confirmed issue, or return the stable
/// refusal for the first project or grammar rule it breaks. The issue key is
/// already normalized by `jira::resolve_issue`; this function does not repair
/// its case a second time.
pub(crate) fn build_branch_name(
    settings: &BranchSettings,
    branch_type: &str,
    issue_key: &str,
    title: &str,
) -> Result<String, String> {
    let allowed = settings.branch_types.as_deref().unwrap_or(&[]);
    let kind = BranchType::parse(branch_type).map_err(|_| TYPE_UNKNOWN.to_owned())?;
    let key = TrackerKey::parse(issue_key).map_err(|refusal| refusal.rule().to_owned())?;
    let branch = BranchName::derive(kind, &key, title);
    if let Some(rules) = settings.branch_rules.as_ref() {
        rules
            .ensure_branch(&branch)
            .map_err(|refusal| match refusal {
                BranchRefusal::TypeNotAllowed => TYPE_UNKNOWN.to_owned(),
                BranchRefusal::ProjectMismatch => BINDING_MISMATCH.to_owned(),
                other => other.rule().to_owned(),
            })?;
    } else {
        if !allowed.contains(&kind) {
            return Err(TYPE_UNKNOWN.to_owned());
        }
        let project = settings.tracker_project_key.as_deref().unwrap_or_default();
        let key_project = key
            .as_str()
            .split_once('-')
            .map(|(project, _)| project)
            .unwrap_or("");
        if key_project != project {
            return Err(BINDING_MISMATCH.to_owned());
        }
    }
    Ok(branch.as_str().to_owned())
}

/// The correction lines printed after a policy refusal, in the project's
/// presentation order.
pub(crate) fn policy_hint_lines(settings: &BranchSettings) -> Vec<String> {
    let project = settings.tracker_project_key.as_deref().unwrap_or("KEY");
    let choices = cli_branch_types(settings);
    let shown = choices
        .iter()
        .filter(|choice| choice.as_str() != "releases" && choice.as_str() != "auto")
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        format!("Expected: <type>/{project}-<number>-<slug> (types: {shown})"),
        format!(
            "Create it deterministically: kontor git --repo <context> checkout -b --from {project}-<number>"
        ),
        "Hotpatch lines are the only keyless form: releases/v<major>.<minor>.<patch>".to_owned(),
    ]
}

/// Derive the effective branch type for `auto` from the Jira issue type,
/// using the same bug/task/release rules as the present command.
pub(crate) fn resolve_branch_type(
    branch_type: &str,
    issue: &JiraIssue,
    allowed: &[BranchType],
) -> String {
    if branch_type != "auto" {
        return branch_type.to_owned();
    }
    let fallback = allowed
        .first()
        .map(|kind| kind.as_str().to_owned())
        .unwrap_or_else(|| "feat".to_owned());
    let lowered = issue.issue_type.to_lowercase();
    if lowered.contains("bug") {
        return if allowed.contains(&BranchType::Fix) {
            "fix".to_owned()
        } else {
            fallback
        };
    }
    if lowered.contains("release") {
        return "releases".to_owned();
    }
    if lowered.contains("task") || lowered.contains("chore") {
        return if allowed.contains(&BranchType::Chore) {
            "chore".to_owned()
        } else {
            fallback
        };
    }
    if allowed.contains(&BranchType::Feat) {
        "feat".to_owned()
    } else {
        fallback
    }
}

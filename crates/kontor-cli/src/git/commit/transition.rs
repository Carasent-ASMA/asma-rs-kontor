//! Resolve `--transition`, refuse before publication, and apply it only after
//! the pull request of the branch is proven open.

use crate::jira::{self, StatusRead};
use crate::output::ExitClass;

use super::super::config::BranchSettings;
use super::policy;
use super::report::{error, interrupted_before_change, say};
use super::target::{Options, Target};

pub(super) enum TransitionPlan {
    None,
    Apply { key: String },
    Refuse(ExitClass),
}

fn describe(target: &Target, branch: &str) -> String {
    let shown = if branch.is_empty() {
        "<unreadable>"
    } else {
        branch
    };
    format!(
        "published repository {} on '{shown}'",
        target.path.display()
    )
}

fn refuse_missing_key(
    target: &Target,
    branch: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> TransitionPlan {
    error(format!(
        "Cannot infer Jira issue key from {}",
        describe(target, branch)
    ));
    say(format!(
        "Use branch names containing issue key, for example: {}",
        policy::example_branch_name(branch_settings, project_key, 6789)
    ));
    TransitionPlan::Refuse(ExitClass::Unexpected)
}

/// Resolve the issue key and read its status before any commit, push or PR.
pub(super) fn prepare(
    options: &Options,
    branch: &str,
    target: &Target,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> TransitionPlan {
    let Some(query) = options.transition.as_deref() else {
        return TransitionPlan::None;
    };
    if query.is_empty() {
        return TransitionPlan::None;
    }
    let Some(key) = resolve_key(branch, project_key) else {
        return refuse_missing_key(target, branch, branch_settings, project_key);
    };
    match jira::read_status(options.config_dir.as_deref(), &key) {
        StatusRead::Interrupted => TransitionPlan::Refuse(interrupted_before_change()),
        StatusRead::Failed(failure) => {
            error(format!(
                "Cannot read Jira status for {key} before publication"
            ));
            say(format!(
                "Reason: {}",
                crate::jira::client::safe_text(&failure.reason)
            ));
            say(format!(
                "Details: {}",
                crate::jira::client::safe_text(&failure.details)
            ));
            TransitionPlan::Refuse(ExitClass::Unexpected)
        }
        StatusRead::Ready(reading) => {
            if reading.category_key.eq_ignore_ascii_case("done") {
                let status = crate::jira::client::safe_text(&reading.name);
                error(format!(
                    "Jira issue {key} is in status '{status}' (Done category)"
                ));
                say("Refusing --transition before any push or PR");
                say("Use `kontor jira transition` for a deliberate reopen");
                TransitionPlan::Refuse(ExitClass::Unexpected)
            } else {
                TransitionPlan::Apply { key }
            }
        }
    }
}

fn resolve_key(branch: &str, project_key: Option<&str>) -> Option<String> {
    let project = project_key
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    jira::issue_key_in_branch(branch, project)
}

/// Apply the prepared transition and note how it reached Jira.
pub(super) fn apply(key: &str, options: &Options) -> ExitClass {
    let Some(query) = options.transition.as_deref() else {
        return ExitClass::Success;
    };
    if query.is_empty() {
        return ExitClass::Success;
    }
    let class = jira::apply_transition(
        key.to_owned(),
        query.to_owned(),
        options.dry_run,
        options.config_dir.clone(),
    );
    if class == ExitClass::Success && options.create_pr && !options.dry_run {
        say("Note: Jira transition was applied immediately via Jira API");
        say(
            "GitHub PR creation does not apply Jira transitions automatically in the GitHub UI; this transition was applied directly via Jira API.",
        );
    }
    class
}

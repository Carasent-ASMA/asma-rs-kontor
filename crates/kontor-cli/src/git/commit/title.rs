//! Pull-request title validation and derivation shared by early preflight and
//! the PR step.

use super::super::config::BranchSettings;
use super::super::gh;
use super::policy;
use super::report::{error, say};
use super::target::Options;

/// Validate an explicit `--pr-title` before any commit, push or PR.
pub(super) fn validate_explicit(
    branch: &str,
    title: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> bool {
    if let Err(problem) =
        policy::validate_pr_title_for_branch(branch, title, branch_settings, project_key)
    {
        error(format!(
            "PR title blocked by policy: '{}' refused ({problem})",
            gh::safe_text(title)
        ));
        if let Some(expected) = policy::release_title_expected(branch) {
            say(format!(
                "Use the exact release title the branch prescribes: '{expected}'"
            ));
        } else {
            let project = project_key.unwrap_or("KEY");
            say(format!(
                "Lead the title with the branch's Jira key, e.g. `{project}-1234 Add CSV export`"
            ));
        }
        return false;
    }
    true
}

pub(super) fn resolve(
    branch: &str,
    options: &Options,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
    subjects: &[String],
) -> Result<String, ()> {
    if let Some(title) = options.pr_title.as_deref() {
        if !validate_explicit(branch, title, branch_settings, project_key) {
            return Err(());
        }
        return Ok(title.to_owned());
    }
    let subject = subjects.first().map(String::as_str);
    match policy::derive_pr_title(branch, subject, branch_settings, project_key) {
        Ok(title) => Ok(title),
        Err(problem) => {
            error(format!(
                "PR title blocked by policy: branch '{}' refused ({problem})",
                gh::safe_text(branch)
            ));
            for line in policy::branch_hints(branch_settings, project_key) {
                say(line);
            }
            Err(())
        }
    }
}

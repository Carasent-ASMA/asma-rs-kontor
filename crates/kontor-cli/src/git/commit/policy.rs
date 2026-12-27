//! Publication branch and pull-request title rules shared by `git commit`
//! and `git merge-pr`.

use kontor_core::branch::{BranchName, BranchType};

use super::super::config::BranchSettings;
use super::pr_content;
use super::push;

const CODE_BINDING_MISMATCH: &str = "branch_binding_mismatch";
const CODE_PR_TITLE_KEY_MISSING: &str = "pr_title_key_missing";
const CODE_RELEASE_TITLE_MISMATCH: &str = "release_title_mismatch";

fn policy_error(code: &str) -> String {
    let rule = match code {
        CODE_BINDING_MISMATCH => "the branch key is not a key of the configured tracker project",
        CODE_PR_TITLE_KEY_MISSING => {
            "a pull request title starts with the canonical tracker key and one space"
        }
        CODE_RELEASE_TITLE_MISMATCH => {
            "a releases/v<major>.<minor>.<patch> pull-request title is exactly `Release v<same captured spelling>`"
        }
        _ => "publication policy refused the value",
    };
    format!("{code}: {rule}")
}

pub(super) fn validate_branch(
    branch: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Result<BranchName, String> {
    push::validate_publication_branch(branch, branch_settings, project_key)?;
    BranchName::parse(branch).map_err(|refusal| refusal.rule().to_owned())
}

pub(super) fn release_title_expected(branch: &str) -> Option<String> {
    let parsed = BranchName::parse(branch).ok()?;
    if parsed.branch_type() != BranchType::Releases || parsed.key().is_some() {
        return None;
    }
    let version = branch.strip_prefix("releases/")?;
    Some(format!("Release {version}"))
}

fn title_from_branch(branch: &str) -> Option<String> {
    let parsed = BranchName::parse(branch).ok()?;
    let key = match parsed.key() {
        Some(key) => key.as_str().to_owned(),
        None => return release_title_expected(branch),
    };
    let rest = branch.split_once('/')?.1;
    let slug = rest.strip_prefix(&format!("{key}-"))?;
    Some(format!("{key} {}", slug.replace('-', " ")))
}

fn canonical_key(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    let bytes = project.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        && !number.is_empty()
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn validate_pr_title_key(title: &str, project_key: Option<&str>) -> Result<(), String> {
    let trimmed = title.trim();
    let Some(space) = trimmed.find(' ') else {
        return Err(policy_error(CODE_PR_TITLE_KEY_MISSING));
    };
    let key = &trimmed[..space];
    if !canonical_key(key) {
        return Err(policy_error(CODE_PR_TITLE_KEY_MISSING));
    }
    let after = &trimmed[space + 1..];
    match after.chars().next() {
        Some(character) if !character.is_whitespace() => {}
        _ => return Err(policy_error(CODE_PR_TITLE_KEY_MISSING)),
    }
    if let Some(project) = project_key.map(str::trim).filter(|value| !value.is_empty()) {
        let prefix = key.split_once('-').map(|(prefix, _)| prefix).unwrap_or("");
        if prefix != project {
            return Err(policy_error(CODE_BINDING_MISMATCH));
        }
    }
    Ok(())
}

pub(super) fn validate_pr_title_for_branch(
    branch: &str,
    title: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Result<(), String> {
    validate_branch(branch, branch_settings, project_key)?;
    if let Some(expected) = release_title_expected(branch) {
        if title != expected {
            return Err(policy_error(CODE_RELEASE_TITLE_MISMATCH));
        }
        return Ok(());
    }
    validate_pr_title_key(title, project_key)
}

pub(super) fn derive_pr_title(
    branch: &str,
    commit_subject: Option<&str>,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Result<String, String> {
    validate_branch(branch, branch_settings, project_key)?;
    if let Some(expected) = release_title_expected(branch) {
        return Ok(expected);
    }
    let parsed = BranchName::parse(branch).map_err(|refusal| refusal.rule().to_owned())?;
    let key = parsed
        .key()
        .map(|key| key.as_str().to_owned())
        .ok_or_else(|| policy_error(CODE_RELEASE_TITLE_MISMATCH))?;
    let description = pr_content::readable_subject_description(commit_subject);
    if description.is_empty() {
        return title_from_branch(branch).ok_or_else(|| policy_error(CODE_BINDING_MISMATCH));
    }
    Ok(format!("{key} {description}"))
}

pub(super) fn example_branch_name(
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
    issue_number: u32,
) -> String {
    let types = branch_settings
        .branch_rules
        .as_ref()
        .map(|rules| rules.types.as_slice())
        .or(branch_settings.branch_types.as_deref())
        .unwrap_or(&[]);
    let kind = if types.contains(&BranchType::Feat) {
        "feat"
    } else {
        types.first().map(|kind| kind.as_str()).unwrap_or("feat")
    };
    let project = project_key.unwrap_or("KEY");
    format!("{kind}/{project}-{issue_number}-short-title")
}

pub(super) fn branch_hints(
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Vec<String> {
    push::branch_policy_hints(branch_settings, project_key)
}

pub(super) fn is_protected(branch: &str, base_branch: Option<&str>) -> bool {
    push::is_protected_branch(branch, base_branch)
}

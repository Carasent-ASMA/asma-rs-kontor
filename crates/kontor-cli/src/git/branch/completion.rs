//! Dynamic completion for branch creation options in zsh and fish.

use std::ffi::OsStr;

use clap_complete::engine::CompletionCandidate;

use super::super::checkout::selection;
use super::super::config;
use super::jira;
use super::{hotpatch, infer_branch_scope, name, resolve_current_folder_repo, resolve_target};

/// `--from`: matching Jira issues, with `type: summary` help text. Missing
/// inputs and Jira failures stay silent.
pub(crate) fn issue_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let context = selection::completion_context();
    let Ok((_, settings)) = config::load_branch(context.config_dir.as_deref()) else {
        return Vec::new();
    };
    let Some(issues) = jira::completion_issues(&settings, current) else {
        return Vec::new();
    };
    issues
        .into_iter()
        .map(|issue| {
            let summary: String = issue.summary.chars().take(80).collect();
            let help = format!(
                "{}: {}",
                jira::sanitize(&issue.issue_type),
                jira::sanitize(&summary)
            );
            CompletionCandidate::new(issue.key).help(Some(help.into()))
        })
        .collect()
}

/// `--type`: configured branch types in presentation order, then `releases`
/// and `auto`.
pub(crate) fn branch_type_candidates() -> Vec<CompletionCandidate> {
    let context = selection::completion_context();
    let Ok((_, settings)) = config::load_branch(context.config_dir.as_deref()) else {
        return Vec::new();
    };
    name::cli_branch_types(&settings)
        .into_iter()
        .map(CompletionCandidate::new)
        .collect()
}

/// `--from-hotpatch`: stable version tags, local and one bounded remote read,
/// newest first with no cache file.
pub(crate) fn hotpatch_version_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let Some((settings, _, root, entries, root_alias)) =
        selection::completion_load_branch_workspace()
    else {
        return Vec::new();
    };
    let Ok(cwd) = std::env::current_dir()
        .map(|path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf()))
    else {
        return Vec::new();
    };
    let context = selection::completion_context();
    let scope = context
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| infer_branch_scope(&root, &entries, &root_alias, &cwd));
    let Some(scope) = scope else {
        return Vec::new();
    };
    let Ok((_, expected, entry)) = resolve_target(&scope, &root, &entries, &root_alias, &settings)
    else {
        return Vec::new();
    };
    let repo_path = resolve_current_folder_repo(&cwd, expected, entry.as_ref());
    hotpatch::completion_versions(&repo_path, current)
        .into_iter()
        .map(CompletionCandidate::new)
        .collect()
}

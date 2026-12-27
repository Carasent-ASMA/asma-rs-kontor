//! Dynamic completion for sync scopes, `--repo` and `--remote`.

use std::collections::BTreeSet;
use std::ffi::OsStr;

use clap_complete::engine::CompletionCandidate;

use super::checkout::selection;
use super::gitcmd::worktree_stdout;
use super::workspace::{self, Location};

fn load_completion_workspace() -> Option<workspace::Workspace> {
    let context = selection::completion_context();
    workspace::load_workspace(
        context.config_dir.as_deref(),
        context.project_root.as_deref(),
        super::WorkspaceChange::Read,
    )
    .ok()
}

fn filter_sorted(values: BTreeSet<String>, current: &str) -> Vec<CompletionCandidate> {
    let current = current.to_lowercase();
    if current.is_empty() {
        return values.into_iter().map(CompletionCandidate::new).collect();
    }
    let prefix: Vec<String> = values
        .iter()
        .filter(|value| value.to_lowercase().starts_with(&current))
        .cloned()
        .collect();
    let rest: Vec<String> = values
        .into_iter()
        .filter(|value| {
            let lowered = value.to_lowercase();
            !lowered.starts_with(&current) && lowered.contains(&current)
        })
        .collect();
    prefix
        .into_iter()
        .chain(rest)
        .map(CompletionCandidate::new)
        .collect()
}

/// Scope names for the top-level sync positional and `git --repo`.
pub(crate) fn scope_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let Some(workspace) = load_completion_workspace() else {
        return Vec::new();
    };
    let Ok(entries) = workspace::load_modules(&workspace) else {
        return Vec::new();
    };
    let mut values: BTreeSet<String> = entries
        .iter()
        .flat_map(|entry| [entry.repo_name().to_owned(), entry.path.clone()])
        .collect();
    values.insert(workspace.root_alias.clone());
    values.insert("root".to_owned());
    values.insert("all".to_owned());
    values.insert("*".to_owned());
    filter_sorted(values, current)
}

fn completion_repo_path(workspace: &workspace::Workspace) -> Option<std::path::PathBuf> {
    let context = selection::completion_context();
    let scope = match context.repo.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => Some(value.to_owned()),
        _ => {
            let entries = workspace::load_modules(workspace).unwrap_or_default();
            let cwd = std::env::current_dir()
                .and_then(|path| path.canonicalize())
                .ok()?;
            workspace::infer_scope(workspace, &entries, &cwd)
        }
    };
    let Some(scope) = scope else {
        return Some(workspace.root.clone());
    };
    if workspace::is_root_scope(&scope, &workspace.root_alias)
        || matches!(scope.as_str(), "all" | "*")
    {
        return Some(workspace.root.clone());
    }
    let entries = workspace::load_modules(workspace).unwrap_or_default();
    let Some(entry) = entries
        .iter()
        .find(|entry| entry.path == scope || entry.repo_name() == scope)
    else {
        return Some(workspace.root.clone());
    };
    let checked = workspace::checked_module_path(&workspace.root, &entry.path).ok()?;
    match workspace::classify_module(&checked) {
        Location::OwnedSelf => Some(checked),
        _ => None,
    }
}

/// Remote names for `--remote`, defaulting to `origin` when none are readable.
pub(crate) fn remote_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let mut values = BTreeSet::new();
    let path = load_completion_workspace().and_then(|workspace| completion_repo_path(&workspace));
    if let Some(path) = path
        && let Some(output) = worktree_stdout(&path, &["remote"])
    {
        for line in output.lines() {
            let name = line.trim();
            if !name.is_empty() {
                values.insert(name.to_owned());
            }
        }
    }
    if values.is_empty() {
        values.insert("origin".to_owned());
    }
    let current = current.to_lowercase();
    values
        .into_iter()
        .filter(|value| current.is_empty() || value.to_lowercase().starts_with(&current))
        .map(CompletionCandidate::new)
        .collect()
}

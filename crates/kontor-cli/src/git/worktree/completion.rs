//! Dynamic completion for `kontor worktree`: issues for add, worktrees for
//! remove, and catalog modules for `--mod` in zsh and fish.

use std::ffi::OsStr;

use clap_complete::engine::CompletionCandidate;

use super::super::checkout::selection;
use super::super::{catalog, config, resolve_workspace_root};
use super::remove::{completion_entries, worktree_slugs};
use super::worktrees_root;

fn completion_workspace() -> Option<(
    config::Settings,
    std::path::PathBuf,
    Vec<super::super::catalog::RepoEntry>,
)> {
    let context = selection::completion_context();
    let selected =
        crate::selection::selected_config(context.config_dir.as_deref().map(std::path::Path::new))
            .ok()?;
    let settings = config::load_from_root(&selected.root).ok()?;
    let cwd = std::env::current_dir().ok()?.canonicalize().ok()?;
    let root = resolve_workspace_root(
        &cwd,
        context.project_root.as_deref(),
        &selected.root,
        &settings.repository_catalog,
        super::super::WorkspaceChange::Read,
    )
    .ok()?;
    let mut entries = catalog::load(&root, &settings.repository_catalog).ok()?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Some((settings, root, entries))
}

/// `--mod`: catalog module paths. Missing inputs stay silent.
pub(crate) fn module_candidates() -> Vec<CompletionCandidate> {
    let Some((settings, root, entries)) = completion_workspace() else {
        return Vec::new();
    };
    completion_entries(&root, &settings, &entries, None)
        .into_iter()
        .map(|entry| CompletionCandidate::new(entry.path))
        .collect()
}

/// `remove <issue>`: existing worktree folder names of the selected module
/// (or of every catalog module when `--mod` is not on the command line).
pub(crate) fn remove_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let Some((settings, root, entries)) = completion_workspace() else {
        return Vec::new();
    };
    let context = selection::completion_context();
    let selected = completion_entries(&root, &settings, &entries, context.module.as_deref());
    let root_worktrees = worktrees_root(&root);
    let mut names = std::collections::BTreeSet::new();
    for entry in selected {
        let canonical = if entry.path == "." {
            root.clone()
        } else {
            root.join(&entry.path)
        };
        if !(canonical.join(".git").exists()) {
            continue;
        }
        names.extend(worktree_slugs(&canonical, &root_worktrees));
    }
    names
        .into_iter()
        .filter(|name| name.starts_with(current))
        .map(CompletionCandidate::new)
        .collect()
}

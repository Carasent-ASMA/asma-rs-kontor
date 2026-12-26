//! Scope resolution and current-folder repository inference.

use std::path::{Component, Path};

use super::catalog::RepoEntry;
use super::gitcmd::worktree_stdout;

const DISCOVERY_SKIP: &[&str] = &[
    ".git",
    ".hg",
    ".idea",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".svn",
    ".venv",
    ".vscode",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "venv",
];

/// Match a path, a repository name, or the first folder of a path.
pub(crate) fn resolve(scope: &str, entries: &[RepoEntry]) -> Vec<RepoEntry> {
    let direct: Vec<_> = entries
        .iter()
        .filter(|entry| entry.path == scope || entry.repo_name() == scope)
        .cloned()
        .collect();
    if !direct.is_empty() {
        return direct;
    }
    entries
        .iter()
        .filter(|entry| entry.domain() == scope)
        .cloned()
        .collect()
}

/// Accept a scope that is directly a Git toplevel below the managed worktree
/// root configured by `project.worktree_layout`.
pub(crate) fn worktree_entry(
    workspace_root: &Path,
    worktree_root: &str,
    scope: &str,
) -> Option<RepoEntry> {
    let relative = Path::new(scope);
    if relative.is_absolute()
        || relative
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return None;
    }
    let managed_root = workspace_root.join(worktree_root);
    let managed_root = managed_root.canonicalize().unwrap_or(managed_root);
    let candidate = workspace_root.join(relative);
    let candidate = candidate.canonicalize().ok()?;
    if candidate == managed_root || !candidate.starts_with(&managed_root) || !candidate.is_dir() {
        return None;
    }
    let top = worktree_stdout(&candidate, &["rev-parse", "--show-toplevel"])?;
    let top = Path::new(top.trim()).canonicalize().ok()?;
    if top != candidate {
        return None;
    }
    Some(RepoEntry {
        path: scope.to_owned(),
        url: String::new(),
        branch: String::new(),
    })
}

/// Infer the scope of the current folder inside the workspace.
///
/// A folder outside the workspace selects the whole workspace. Inside it, the
/// deepest declared entry containing the current folder wins, and a repository
/// marker on the path from the workspace root finds a linked worktree or
/// nested repository.
pub(crate) fn infer_from_cwd(
    workspace_root: &Path,
    entries: &[RepoEntry],
    root_alias: &str,
) -> Option<String> {
    let root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let cwd = std::env::current_dir().ok()?.canonicalize().ok()?;
    if !cwd.starts_with(&root) {
        return None;
    }

    let mut all = entries.to_vec();
    if let Some(discovered) = discover_on_cwd_path(&root, &cwd)
        && !all.iter().any(|entry| entry.path == discovered)
    {
        all.push(RepoEntry {
            path: discovered,
            url: String::new(),
            branch: String::new(),
        });
    }
    all.sort_by(|left, right| left.path.cmp(&right.path));
    let mut best: Option<&RepoEntry> = None;
    let mut best_depth: isize = -1;
    for entry in &all {
        let repo_path = if entry.path == "." {
            root.clone()
        } else {
            root.join(&entry.path)
        };
        if !cwd.starts_with(&repo_path) {
            continue;
        }
        let depth = if entry.path == "." {
            0
        } else {
            entry.path.split('/').count() as isize
        };
        if depth > best_depth {
            best = Some(entry);
            best_depth = depth;
        }
    }
    Some(match best {
        Some(entry) if entry.path != "." => entry.path.clone(),
        _ => root_alias.to_owned(),
    })
}

/// The first repository marker on the path from the workspace root down to
/// the current directory, which is the only discovered repository that can
/// contain this directory. Returns None below a skipped directory or when no
/// intermediate directory carries a marker.
fn discover_on_cwd_path(workspace_root: &Path, cwd: &Path) -> Option<String> {
    let relative = cwd.strip_prefix(workspace_root).ok()?;
    let components: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for depth in 1..=components.len() {
        if DISCOVERY_SKIP.contains(&components[depth - 1].as_str()) {
            return None;
        }
        let candidate = components[..depth]
            .iter()
            .fold(workspace_root.to_path_buf(), |path, part| path.join(part));
        if std::fs::symlink_metadata(candidate.join(".git")).is_ok() {
            return Some(components[..depth].join("/"));
        }
    }
    None
}

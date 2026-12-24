//! Scope resolution and current-folder repository inference.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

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
    })
}

/// Infer the scope the current folder is in, matching the present command.
pub(crate) fn infer_from_cwd(
    workspace_root: &Path,
    entries: &[RepoEntry],
    root_alias: &str,
) -> Option<String> {
    let root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let cwd = std::env::current_dir().ok()?.canonicalize().ok()?;

    if cwd.starts_with(&root) {
        let mut all = entries.to_vec();
        if let Some(discovered) = discover_on_cwd_path(&root, &cwd)
            && !all.iter().any(|entry| entry.path == discovered)
        {
            all.push(RepoEntry {
                path: discovered,
                url: String::new(),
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
        return Some(match best {
            Some(entry) if entry.path != "." => entry.path.clone(),
            _ => root_alias.to_owned(),
        });
    }

    let detected = detect_current_repo(&cwd)?;
    if detected == root {
        return Some(root_alias.to_owned());
    }
    let mut catalog: Vec<&RepoEntry> = entries.iter().collect();
    catalog.sort_by(|left, right| left.path.cmp(&right.path));
    for entry in &catalog {
        let repo_path = if entry.path == "." {
            root.clone()
        } else {
            let joined = root.join(&entry.path);
            joined.canonicalize().unwrap_or(joined)
        };
        if detected == repo_path {
            return Some(if entry.path == "." {
                root_alias.to_owned()
            } else {
                entry.path.clone()
            });
        }
    }
    let current_urls = normalized_remote_urls(&detected);
    if !current_urls.is_empty() {
        for entry in &catalog {
            if let Some(url) = normalize_url(&entry.url)
                && current_urls.contains(&url)
            {
                return Some(if entry.path == "." {
                    root_alias.to_owned()
                } else {
                    entry.path.clone()
                });
            }
        }
    }
    // The conservative repository-name fallback considers every repository the
    // nested walk discovers, so ambiguity stays visible. Defer that walk until
    // the direct path and remote-URL matches above did not answer.
    let discovered = discover_nested(&root, entries);
    let mut all = entries.to_vec();
    all.extend(discovered);
    all.sort_by(|left, right| left.path.cmp(&right.path));
    infer_from_repo_name(&detected, &all)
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

fn detect_current_repo(cwd: &Path) -> Option<PathBuf> {
    let output = worktree_stdout(cwd, &["rev-parse", "--show-toplevel"])?;
    let value = output.trim();
    if value.is_empty() {
        return None;
    }
    Path::new(value).canonicalize().ok()
}

fn normalized_remote_urls(repo: &Path) -> BTreeSet<String> {
    let Some(output) = worktree_stdout(repo, &["remote", "-v"]) else {
        return BTreeSet::new();
    };
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let _name = parts.next()?;
            let url = parts.next()?;
            normalize_url(url)
        })
        .collect()
}

fn normalize_url(url: &str) -> Option<String> {
    let value = url.trim();
    if value.is_empty() {
        return None;
    }
    let (host, path) = parse_url(value)?;
    if host.is_empty() || path.is_empty() {
        return None;
    }
    let path = path
        .strip_suffix(".git")
        .unwrap_or(&path)
        .trim_matches('/')
        .to_lowercase();
    Some(format!("{}/{path}", host.to_lowercase()))
}

fn parse_url(url: &str) -> Option<(String, String)> {
    if let Some(rest) = url.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        return Some((host.to_owned(), path.to_owned()));
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let (authority, path) = rest.split_once('/')?;
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let host = authority.rsplit('@').next().unwrap_or(authority);
        if !host.is_empty() && !path.is_empty() {
            return Some((host.to_owned(), format!("/{path}")));
        }
    }
    None
}

fn infer_from_repo_name(detected: &Path, entries: &[RepoEntry]) -> Option<String> {
    let repo_name = detected
        .file_name()?
        .to_string_lossy()
        .trim()
        .to_lowercase();
    if repo_name.is_empty() {
        return None;
    }
    let mut matches = BTreeSet::new();
    for entry in entries {
        let repo_entry_name = entry.repo_name().to_lowercase();
        let path_name = Path::new(&entry.path)
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if entry.path.to_lowercase() == repo_name
            || repo_entry_name == repo_name
            || path_name == repo_name
        {
            matches.insert(entry.path.clone());
        }
    }
    if matches.len() == 1 {
        matches.into_iter().next()
    } else {
        None
    }
}

fn discover_nested(workspace_root: &Path, entries: &[RepoEntry]) -> Vec<RepoEntry> {
    let mut seen: BTreeSet<String> = entries.iter().map(|entry| entry.path.clone()).collect();
    let mut discovered = Vec::new();
    walk(workspace_root, workspace_root, &mut seen, &mut discovered);
    discovered
}

fn walk(
    workspace_root: &Path,
    current: &Path,
    seen: &mut BTreeSet<String>,
    discovered: &mut Vec<RepoEntry>,
) {
    let Ok(read) = std::fs::read_dir(current) else {
        return;
    };
    let mut directories = Vec::new();
    let mut has_git_marker = false;
    for entry in read.flatten() {
        let name = entry.file_name();
        let name_text = name.to_string_lossy().into_owned();
        if name_text == ".git" {
            has_git_marker = true;
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            directories.push(entry.path());
        }
    }
    let is_root = current == workspace_root;
    if !is_root && has_git_marker {
        if let Ok(relative) = current.strip_prefix(workspace_root) {
            let relative = relative.to_string_lossy().replace('\\', "/");
            if !relative.is_empty() && seen.insert(relative.clone()) {
                discovered.push(RepoEntry {
                    path: relative,
                    url: String::new(),
                });
            }
        }
        return;
    }
    for directory in directories {
        let Some(name) = directory.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if DISCOVERY_SKIP.contains(&name) {
            continue;
        }
        walk(workspace_root, &directory, seen, discovered);
    }
}

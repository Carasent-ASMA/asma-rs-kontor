//! Repository resolution shared by the local Git commands: workspace root,
//! catalog path, short name, managed linked worktree and the current folder's
//! repository.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::catalog::RepoEntry;
use super::checkout::selection;
use super::config::Settings;

pub(crate) fn current_dir() -> Result<PathBuf, &'static str> {
    std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .map_err(|_| "the current folder cannot be read")
}

pub(crate) fn resolve_target(
    scope: &str,
    root: &Path,
    entries: &[RepoEntry],
    root_alias: &str,
    settings: &Settings,
) -> Result<(String, PathBuf, Option<RepoEntry>), String> {
    if selection::is_root_scope(scope, root_alias) {
        return Ok((root_alias.to_owned(), root.to_path_buf(), None));
    }
    let Some(entry) =
        selection::resolve_single_entry(scope, entries, root, &settings.worktree_root)
    else {
        return Err(format!("Submodule not found (or ambiguous): {scope}"));
    };
    let label = entry.path.clone();
    let expected = if entry.path == "." {
        root.to_path_buf()
    } else {
        root.join(&entry.path)
    };
    Ok((label, expected, Some(entry)))
}

pub(crate) fn resolve_current_folder_repo(
    cwd: &Path,
    expected: PathBuf,
    entry: Option<&RepoEntry>,
) -> PathBuf {
    let expected = expected.canonicalize().unwrap_or(expected);
    let Some(current_root) = git_toplevel(cwd) else {
        return expected;
    };
    if current_root == expected || same_repo(&current_root, &expected, entry) {
        return current_root;
    }
    expected
}

pub(crate) fn git_toplevel(path: &Path) -> Option<PathBuf> {
    let output = super::gitcmd::worktree_stdout(path, &["rev-parse", "--show-toplevel"])?;
    let value = output.trim();
    if value.is_empty() {
        return None;
    }
    Some(
        Path::new(value)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(value)),
    )
}

pub(crate) fn git_common_dir(path: &Path) -> Option<PathBuf> {
    let output = super::gitcmd::worktree_stdout(path, &["rev-parse", "--git-common-dir"])?;
    let value = output.trim();
    if value.is_empty() {
        return None;
    }
    let relative = Path::new(value);
    let resolved = if relative.is_absolute() {
        relative.to_path_buf()
    } else {
        path.join(relative)
    };
    Some(resolved.canonicalize().unwrap_or(resolved))
}

fn same_repo(current: &Path, expected: &Path, entry: Option<&RepoEntry>) -> bool {
    let entry_url = entry
        .map(|entry| normalize_git_url(&entry.url))
        .filter(|value| !value.is_empty());
    if let Some(configured) = entry_url.as_deref() {
        let current_urls = remote_urls(current);
        if !current_urls.is_empty() && current_urls.contains(configured) {
            return true;
        }
    }
    same_repository(current, expected)
}

/// Whether two paths belong to the same Git repository or carry a shared
/// remote URL. The current folder's repository may be a linked worktree or an
/// external clone of a catalog entry.
pub(crate) fn same_repository(left: &Path, right: &Path) -> bool {
    let left = left.canonicalize().unwrap_or_else(|_| left.to_path_buf());
    let right = right.canonicalize().unwrap_or_else(|_| right.to_path_buf());
    if left == right {
        return true;
    }
    if let (Some(left_common), Some(right_common)) = (git_common_dir(&left), git_common_dir(&right))
        && left_common == right_common
    {
        return true;
    }
    let left_urls = remote_urls(&left);
    if left_urls.is_empty() {
        return false;
    }
    let right_urls = remote_urls(&right);
    left_urls.iter().any(|url| right_urls.contains(url))
}

fn remote_urls(path: &Path) -> BTreeSet<String> {
    let mut urls = BTreeSet::new();
    let Some(output) = super::gitcmd::worktree_stdout(path, &["remote", "-v"]) else {
        return urls;
    };
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 {
            let normalized = normalize_git_url(parts[1]);
            if !normalized.is_empty() {
                urls.insert(normalized);
            }
        }
    }
    urls
}

fn normalize_git_url(url: &str) -> String {
    let mut value = url.trim().to_lowercase();
    value = value.strip_suffix(".git").unwrap_or(&value).to_owned();
    if let Some(rest) = value.strip_prefix("git@") {
        value = rest.replacen(':', "/", 1);
    } else if let Some(rest) = value.strip_prefix("https://") {
        value = strip_url_user(rest);
    } else if let Some(rest) = value.strip_prefix("http://") {
        value = strip_url_user(rest);
    }
    value.trim_matches('/').to_owned()
}

fn strip_url_user(value: &str) -> String {
    match value.split_once('@') {
        Some((_, rest)) => rest.to_owned(),
        None => value.to_owned(),
    }
}

pub(crate) fn infer_branch_scope(
    root: &Path,
    entries: &[RepoEntry],
    root_alias: &str,
    cwd: &Path,
) -> Option<String> {
    if let Some(scope) = super::scope::infer_from_cwd(root, entries, root_alias) {
        return Some(scope);
    }
    let detected = git_toplevel(cwd)?;
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut candidate_entries: Vec<(String, PathBuf)> =
        vec![(".".to_owned(), canonical_root.clone())];
    for entry in entries {
        let path = if entry.path == "." {
            canonical_root.clone()
        } else {
            root.join(&entry.path)
                .canonicalize()
                .unwrap_or_else(|_| root.join(&entry.path))
        };
        candidate_entries.push((entry.path.clone(), path));
    }
    for (path_key, path) in &candidate_entries {
        if *path == detected {
            return Some(if path_key == "." {
                root_alias.to_owned()
            } else {
                path_key.clone()
            });
        }
    }
    if let Some(common) = git_common_dir(&detected) {
        for (path_key, path) in &candidate_entries {
            if git_common_dir(path).as_ref() == Some(&common) {
                return Some(if path_key == "." {
                    root_alias.to_owned()
                } else {
                    path_key.clone()
                });
            }
        }
    }
    let current_urls = remote_urls(&detected);
    if !current_urls.is_empty() {
        for entry in entries {
            let configured = normalize_git_url(&entry.url);
            if !configured.is_empty() && current_urls.contains(&configured) {
                return Some(if entry.path == "." {
                    root_alias.to_owned()
                } else {
                    entry.path.clone()
                });
            }
        }
    }
    let repo_name = detected
        .file_name()
        .and_then(OsStr::to_str)
        .map(str::trim)
        .map(str::to_lowercase)?;
    let mut matches = BTreeSet::new();
    for entry in entries {
        let candidates = [
            entry.path.to_lowercase(),
            entry.repo_name().to_lowercase(),
            Path::new(&entry.path)
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or("")
                .to_lowercase(),
        ];
        if candidates.contains(&repo_name) {
            matches.insert(entry.path.clone());
        }
    }
    if matches.len() == 1 {
        return matches.into_iter().next();
    }
    None
}

//! Workspace repository topology and selection shared by sync, pull, prune,
//! pointer verification and sync-check.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use clap::ArgMatches;
use serde_json::Value as Json;

use super::catalog::{self, RepoEntry};
use super::checkout::process::{self, RunResult};
use super::checkout::selection;
use super::config::{self, Settings};
use super::gitcmd::worktree_stdout;
use super::repo;
use super::resolve_workspace_root;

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

pub(crate) struct Workspace {
    pub settings: Settings,
    pub root: PathBuf,
    pub root_alias: String,
}

pub(crate) fn option(matches: &ArgMatches, name: &str) -> Option<String> {
    matches.try_get_one::<String>(name).ok().flatten().cloned()
}

pub(crate) fn repo_option(git_matches: &ArgMatches, matches: &ArgMatches) -> Option<String> {
    option(matches, "repo")
        .or_else(|| option(git_matches, "repo"))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub(crate) fn load_workspace(
    config_dir: Option<&str>,
    project_root: Option<&str>,
    change: super::WorkspaceChange<'_>,
) -> Result<Workspace, String> {
    let cwd = std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .map_err(|_| "the current folder cannot be read".to_owned())?;
    let selected = crate::selection::selected_config(config_dir.map(Path::new))?;
    let settings = config::load_from_root(&selected.root)?;
    let root = resolve_workspace_root(
        &cwd,
        project_root,
        &selected.root,
        &settings.repository_catalog,
        change,
    )?;
    let root_alias = selection::root_alias(&root, &settings);
    Ok(Workspace {
        settings,
        root,
        root_alias,
    })
}

pub(crate) fn load_catalog_strict(workspace: &Workspace) -> Result<Vec<RepoEntry>, String> {
    catalog::load_with_default(
        &workspace.root,
        &workspace.settings.repository_catalog,
        workspace.settings.base_branch.as_deref(),
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn load_verification_entries(workspace: &Workspace) -> Result<Vec<RepoEntry>, String> {
    let base = workspace
        .settings
        .base_branch
        .as_deref()
        .ok_or("project.forge.base_branch is missing")?;
    let catalog_path = workspace.root.join(&workspace.settings.repository_catalog);
    if !catalog_path.is_file() {
        return load_declared_submodules(&workspace.root, Some(base));
    }
    catalog::load_with_default(
        &workspace.root,
        &workspace.settings.repository_catalog,
        Some(base),
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn load_modules(workspace: &Workspace) -> Result<Vec<RepoEntry>, String> {
    let catalog_path = workspace.root.join(&workspace.settings.repository_catalog);
    let mut entries = if catalog_path.is_file() {
        load_catalog_strict(workspace)?
    } else {
        load_declared_submodules(&workspace.root, workspace.settings.base_branch.as_deref())?
    };
    let mut seen: BTreeSet<String> = entries.iter().map(|entry| entry.path.clone()).collect();
    let mut discovered = Vec::new();
    walk_nested(&workspace.root, &workspace.root, &mut seen, &mut discovered);
    discovered.sort();
    for path in discovered {
        entries.push(RepoEntry {
            path,
            url: String::new(),
            branch: workspace.settings.base_branch.clone().unwrap_or_default(),
        });
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(entries)
}

fn walk_nested(root: &Path, current: &Path, seen: &mut BTreeSet<String>, out: &mut Vec<String>) {
    let Ok(read) = fs::read_dir(current) else {
        return;
    };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if DISCOVERY_SKIP.contains(&name.to_string_lossy().as_ref()) {
            continue;
        }
        if fs::symlink_metadata(path.join(".git")).is_ok() {
            if let Ok(relative) = path.strip_prefix(root) {
                let posix = relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                if !posix.is_empty() && seen.insert(posix.clone()) {
                    out.push(posix);
                }
            }
            continue;
        }
        walk_nested(root, &path, seen, out);
    }
}

pub(crate) fn load_declared_submodules(
    root: &Path,
    default_branch: Option<&str>,
) -> Result<Vec<RepoEntry>, String> {
    let path = root.join(".gitmodules");
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    let mut section_name = String::new();
    let mut module_path = String::new();
    let mut url = String::new();
    let mut branch: Option<String> = None;
    let flush = |name: &str,
                 module_path: &str,
                 url: &str,
                 branch: &Option<String>,
                 entries: &mut Vec<RepoEntry>|
     -> Result<(), String> {
        if module_path.trim().is_empty() {
            return Ok(());
        }
        let value = branch
            .clone()
            .or_else(|| default_branch.map(str::to_owned))
            .ok_or("project.forge.base_branch is missing")?;
        if !catalog::branch_name_ok(&value) {
            return Err(format!(
                ".gitmodules branch for {} is not a valid Git branch name",
                if name.is_empty() { module_path } else { name }
            ));
        }
        entries.push(RepoEntry {
            path: module_path.trim().to_owned(),
            url: url.trim().to_owned(),
            branch: value,
        });
        Ok(())
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            flush(&section_name, &module_path, &url, &branch, &mut entries)?;
            module_path.clear();
            url.clear();
            branch = None;
            let header = inner.trim();
            section_name = if let Some(rest) = header.strip_prefix("submodule ") {
                rest.trim().trim_matches('"').to_owned()
            } else {
                String::new()
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').to_owned();
        match key.as_str() {
            "path" => module_path = value,
            "url" => url = value,
            "branch" => branch = Some(value),
            _ => {}
        }
    }
    flush(&section_name, &module_path, &url, &branch, &mut entries)?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(entries)
}

pub(crate) fn load_registry(workspace: &Workspace) -> Option<Json> {
    let relative = workspace.settings.repository_scopes.as_deref()?;
    let value = fs::read_to_string(workspace.root.join(relative))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Json::Null);
    Some(value)
}

pub(crate) fn resolve_scope(
    scope: &str,
    entries: &[RepoEntry],
    registry: Option<&Json>,
) -> Vec<RepoEntry> {
    if scope.is_empty() {
        return entries.to_vec();
    }
    if let Some(target) = registry
        .and_then(|registry| registry.get("aliases"))
        .and_then(Json::as_object)
        .and_then(|aliases| aliases.get(scope))
        .and_then(Json::as_str)
    {
        return entries
            .iter()
            .filter(|entry| entry.path == target)
            .cloned()
            .collect();
    }
    if let Some(domain) = registry
        .and_then(|registry| registry.get("domains"))
        .and_then(Json::as_object)
        .and_then(|domains| domains.get(scope))
        .and_then(Json::as_object)
    {
        let mut paths = Vec::new();
        for key in ["apps", "services", "sharedDeps"] {
            if let Some(values) = domain.get(key).and_then(Json::as_array) {
                for value in values {
                    if let Some(text) = value.as_str() {
                        paths.push(text.to_owned());
                    } else {
                        paths.push(value.to_string());
                    }
                }
            }
        }
        let selected: Vec<RepoEntry> = entries
            .iter()
            .filter(|entry| paths.contains(&entry.path))
            .cloned()
            .collect();
        if !selected.is_empty() {
            return selected;
        }
    }
    let direct: Vec<RepoEntry> = entries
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

pub(crate) fn first_line(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}

pub(crate) fn combined_output(result: &RunResult) -> String {
    if result.stderr.trim().is_empty() {
        result.stdout.trim().to_owned()
    } else {
        result.stderr.trim().to_owned()
    }
}

pub(crate) fn rev_count(path: &Path, range: &str) -> Option<usize> {
    let result = process::read_git(path, &["rev-list", "--count", range], false);
    if !result.success() {
        return None;
    }
    let value = result.stdout.trim();
    if value.is_empty() {
        return Some(0);
    }
    value.parse::<usize>().ok()
}

pub(crate) fn parallel_map<I, T, F>(items: &[I], jobs: u64, task: F) -> Vec<Option<T>>
where
    I: Sync,
    T: Send,
    F: Fn(usize, &I) -> T + Sync,
{
    let workers = usize::try_from(jobs)
        .unwrap_or(items.len().max(1))
        .clamp(1, 64)
        .min(items.len().max(1));
    if workers <= 1 {
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| (!process::interrupted()).then(|| task(index, item)))
            .collect();
    }
    let next = AtomicUsize::new(0);
    let results: std::sync::Mutex<Vec<Option<T>>> =
        std::sync::Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let (next, task, results) = (&next, &task, &results);
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    let value = (!process::interrupted()).then(|| task(index, item));
                    if let Ok(mut slots) = results.lock() {
                        slots[index] = value;
                    }
                }
            });
        }
    });
    results.into_inner().unwrap_or_default()
}

pub(crate) fn is_root_scope(scope: &str, root_alias: &str) -> bool {
    scope == root_alias || matches!(scope, "root" | ".")
}

pub(crate) fn infer_scope(
    workspace: &Workspace,
    entries: &[RepoEntry],
    cwd: &Path,
) -> Option<String> {
    repo::infer_branch_scope(&workspace.root, entries, &workspace.root_alias, cwd)
}

pub(crate) fn safe_module_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        && path.split('/').all(|part| {
            !part.is_empty() && !matches!(part, "." | ".." | ".git") && !part.starts_with('-')
        })
}

pub(crate) fn checked_module_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if !safe_module_path(relative) {
        return Err("unsafe module path".to_owned());
    }
    let root_real = root
        .canonicalize()
        .map_err(|_| "workspace root cannot be read".to_owned())?;
    let parts: Vec<&str> = relative.split('/').collect();
    let mut current = root_real;
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("module path is a symlink".to_owned());
            }
            Ok(meta) if index + 1 < parts.len() && !meta.is_dir() => {
                return Err("module path parent is not a directory".to_owned());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("module path cannot be read".to_owned()),
        }
    }
    Ok(current)
}

pub(crate) enum Location {
    Missing,
    Empty,
    OwnedSelf,
    OwnedOther,
    NotRepo,
    Unsafe(String),
}

pub(crate) fn classify_module(path: &Path) -> Location {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Location::Missing,
        Err(_) => return Location::Unsafe("module path cannot be read".to_owned()),
        Ok(meta) if meta.file_type().is_symlink() => {
            return Location::Unsafe("path is a symlink".to_owned());
        }
        Ok(meta) if !meta.is_dir() => return Location::Unsafe("not a git checkout".to_owned()),
        Ok(_) => {}
    }
    if let Ok(mut read) = fs::read_dir(path)
        && read.next().is_none()
    {
        return Location::Empty;
    }
    let Some(top) = worktree_stdout(path, &["rev-parse", "--show-toplevel"]) else {
        return Location::NotRepo;
    };
    let top = Path::new(top.trim());
    let top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    let expected = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if top == expected {
        Location::OwnedSelf
    } else {
        Location::OwnedOther
    }
}

pub(crate) fn validate_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
        || trimmed.contains("::")
    {
        return Err("unsafe module address".to_owned());
    }
    Ok(())
}

pub(crate) fn validate_branch(branch: &str) -> Result<(), String> {
    if !catalog::branch_name_ok(branch) {
        return Err(format!("invalid Git branch name: {branch}"));
    }
    Ok(())
}

pub(crate) fn validate_remote(remote: &str) -> Result<(), String> {
    if remote.is_empty()
        || remote.starts_with('-')
        || remote.starts_with('/')
        || remote.ends_with('/')
        || remote.ends_with('.')
        || remote.contains("..")
        || remote.contains("@{")
        || remote.contains("//")
        || remote.chars().any(|character| {
            character.is_control() || character.is_whitespace() || " ~^:?*[\\".contains(character)
        })
    {
        return Err(format!("invalid Git remote name: {remote}"));
    }
    Ok(())
}

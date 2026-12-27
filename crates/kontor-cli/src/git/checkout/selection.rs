//! Workspace, scope and linked-dependency selection for `git checkout`, plus
//! dynamic branch completion through the same command tree.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use clap_complete::engine::CompletionCandidate;
use serde_json::Value as Json;

use super::super::catalog::{self, RepoEntry};
use super::super::config::{self, BranchSettings, Settings};
use super::super::gitcmd::worktree_stdout;
use super::super::scope as workspace_scope;

#[derive(Debug, Clone, Default)]
pub(crate) struct CompletionContext {
    pub repo: Option<String>,
    pub module: Option<String>,
    pub config_dir: Option<String>,
    pub project_root: Option<String>,
}

static COMPLETION_CONTEXT: OnceLock<CompletionContext> = OnceLock::new();

/// Capture the flags on the raw completion command line. The completion engine
/// calls value candidates without arguments, so the selected repository is
/// recorded here before clap parses the completion request.
pub(super) fn capture_completion_context() {
    let mut context = CompletionContext::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            continue;
        };
        let mut take = |name: &str, slot: &mut Option<String>| -> bool {
            if let Some(value) = text.strip_prefix(&format!("{name}=")) {
                *slot = Some(value.to_owned());
                return true;
            }
            if text == name {
                if let Some(value) = args.next().and_then(|value| value.into_string().ok()) {
                    *slot = Some(value);
                }
                return true;
            }
            false
        };
        if take("--repo", &mut context.repo) {
            continue;
        }
        if take("--mod", &mut context.module) {
            continue;
        }
        if take("--config-dir", &mut context.config_dir) {
            continue;
        }
        take("--project-root", &mut context.project_root);
    }
    let _ = COMPLETION_CONTEXT.set(context);
}

/// Branch names of the chosen repository, from Git itself. Any missing config,
/// workspace, repository or Git stays silent and yields no candidates.
pub(super) fn completion_candidates() -> Vec<CompletionCandidate> {
    let context = COMPLETION_CONTEXT.get().cloned().unwrap_or_default();
    let Ok(selected) =
        crate::selection::selected_config(context.config_dir.as_deref().map(Path::new))
    else {
        return Vec::new();
    };
    let Ok(settings) = config::load_from_root(&selected.root) else {
        return Vec::new();
    };
    let Ok(cwd) = std::env::current_dir().and_then(|path| path.canonicalize()) else {
        return Vec::new();
    };
    let Ok(root) = super::super::resolve_workspace_root(
        &cwd,
        context.project_root.as_deref(),
        &selected.root,
        &settings.repository_catalog,
        super::super::WorkspaceChange::Read,
    ) else {
        return Vec::new();
    };
    let Ok(mut entries) = catalog::load(&root, &settings.repository_catalog) else {
        return Vec::new();
    };
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let root_alias = root_alias(&root, &settings);
    let explicit = context
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let scope = explicit
        .map(str::to_owned)
        .or_else(|| workspace_scope::infer_from_cwd(&root, &entries, &root_alias));
    let Some(scope) = scope else {
        return Vec::new();
    };
    let branches = if is_root_scope(&scope, &root_alias) {
        list_repo_branches(&root)
    } else if matches!(scope.as_str(), "all" | "*") {
        common_branches(&root, &entries)
    } else {
        let Some(entry) = resolve_single_entry(&scope, &entries, &root, &settings.worktree_root)
        else {
            return Vec::new();
        };
        let path = if entry.path == "." {
            root.clone()
        } else {
            root.join(&entry.path)
        };
        list_repo_branches(&path)
    };
    branches.into_iter().map(CompletionCandidate::new).collect()
}

fn list_repo_branches(repo_path: &Path) -> Vec<String> {
    let Some(output) = worktree_stdout(
        repo_path,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes/origin",
        ],
    ) else {
        return Vec::new();
    };
    let mut names = BTreeSet::new();
    for raw in output.lines() {
        let value = raw.trim();
        if let Some(name) = value.strip_prefix("refs/heads/")
            && !name.is_empty()
        {
            names.insert(name.to_owned());
        } else if let Some(name) = value.strip_prefix("refs/remotes/origin/")
            && !name.is_empty()
            && name != "HEAD"
        {
            names.insert(name.to_owned());
        }
    }
    names.into_iter().collect()
}

fn common_branches(root: &Path, entries: &[RepoEntry]) -> Vec<String> {
    let modules: Vec<&RepoEntry> = entries.iter().filter(|entry| entry.path != ".").collect();
    if modules.is_empty() {
        return Vec::new();
    }
    let mut common: Option<BTreeSet<String>> = None;
    for entry in modules {
        let repo_path = root.join(&entry.path);
        let branches: BTreeSet<String> = list_repo_branches(&repo_path).into_iter().collect();
        common = Some(match common {
            None => branches,
            Some(current) => current.intersection(&branches).cloned().collect(),
        });
        if common.as_ref().is_some_and(BTreeSet::is_empty) {
            return Vec::new();
        }
    }
    common
        .map(|set| set.into_iter().collect())
        .unwrap_or_default()
}

pub(crate) fn completion_context() -> CompletionContext {
    COMPLETION_CONTEXT.get().cloned().unwrap_or_default()
}

pub(crate) fn completion_load_branch_workspace()
-> Option<(Settings, BranchSettings, PathBuf, Vec<RepoEntry>, String)> {
    let context = completion_context();
    let selected =
        crate::selection::selected_config(context.config_dir.as_deref().map(Path::new)).ok()?;
    let (settings, branch) = config::load_branch_from_root(&selected.root).ok()?;
    let cwd = std::env::current_dir().ok()?.canonicalize().ok()?;
    let root = super::super::resolve_workspace_root(
        &cwd,
        context.project_root.as_deref(),
        &selected.root,
        &settings.repository_catalog,
        super::super::WorkspaceChange::Read,
    )
    .ok()?;
    let mut entries = catalog::load(&root, &settings.repository_catalog).ok()?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let alias = root_alias(&root, &settings);
    Some((settings, branch, root, entries, alias))
}

pub(crate) fn root_alias(root: &Path, settings: &Settings) -> String {
    match settings.root_alias.as_deref() {
        Some(alias) => alias.to_owned(),
        None => root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".to_owned()),
    }
}

pub(crate) fn is_root_scope(scope: &str, root_alias: &str) -> bool {
    scope == root_alias || matches!(scope, "root" | ".")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopeKind {
    Root,
    All,
    Single,
}

#[derive(Debug, Clone)]
pub(super) struct ChosenRepo {
    pub label: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub(super) struct Selection {
    pub kind: ScopeKind,
    pub repos: Vec<ChosenRepo>,
    pub primary_label: String,
}

pub(crate) fn resolve_single_entry(
    scope: &str,
    entries: &[RepoEntry],
    root: &Path,
    worktree_root: &str,
) -> Option<RepoEntry> {
    let path_matches: Vec<&RepoEntry> =
        entries.iter().filter(|entry| entry.path == scope).collect();
    if path_matches.len() == 1 {
        return Some(path_matches[0].clone());
    }
    let name_matches: Vec<&RepoEntry> = entries
        .iter()
        .filter(|entry| entry.repo_name() == scope)
        .collect();
    if name_matches.len() == 1 {
        return Some(name_matches[0].clone());
    }
    workspace_scope::worktree_entry(root, worktree_root, scope)
}

pub(super) fn select_repos(
    scope: &str,
    root: &Path,
    entries: &[RepoEntry],
    settings: &Settings,
    root_alias: &str,
) -> Result<Selection, String> {
    if is_root_scope(scope, root_alias) {
        return Ok(Selection {
            kind: ScopeKind::Root,
            repos: vec![ChosenRepo {
                label: root_alias.to_owned(),
                path: root.to_path_buf(),
            }],
            primary_label: root_alias.to_owned(),
        });
    }
    if matches!(scope, "all" | "*") {
        let mut seen = HashSet::new();
        let mut repos = Vec::new();
        for entry in entries.iter().filter(|entry| entry.path != ".") {
            let repo_path = resolve_path(&root.join(&entry.path));
            if seen.insert(repo_path.clone()) {
                repos.push(ChosenRepo {
                    label: entry.path.clone(),
                    path: repo_path,
                });
            }
        }
        if repos.is_empty() {
            return Err("No submodules found for scope 'all'".to_owned());
        }
        return Ok(Selection {
            kind: ScopeKind::All,
            repos,
            primary_label: String::new(),
        });
    }

    let entry = resolve_single_entry(scope, entries, root, &settings.worktree_root)
        .ok_or_else(|| format!("Scope not found (or ambiguous): {scope}"))?;
    if entry.path == "." {
        return Err("Use a submodule context for checkout fanout".to_owned());
    }
    let target_path = resolve_path(&root.join(&entry.path));
    let mut repos = vec![ChosenRepo {
        label: entry.path.clone(),
        path: target_path.clone(),
    }];
    let mut seen = HashSet::from([target_path]);
    let dependencies = linked_dependencies_from_package_json(&entry, entries, root);
    for dependency in dependencies {
        let path = resolve_path(&root.join(&dependency.path));
        if seen.insert(path.clone()) {
            repos.push(ChosenRepo {
                label: dependency.path,
                path,
            });
        }
    }
    Ok(Selection {
        kind: ScopeKind::Single,
        repos,
        primary_label: entry.path,
    })
}

fn resolve_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn linked_dependencies_from_package_json(
    target: &RepoEntry,
    entries: &[RepoEntry],
    root: &Path,
) -> Vec<RepoEntry> {
    let repo_path = if target.path == "." {
        root.to_path_buf()
    } else {
        root.join(&target.path)
    };
    let Ok(text) = std::fs::read_to_string(repo_path.join("package.json")) else {
        return Vec::new();
    };
    let Ok(payload) = serde_json::from_str::<Json>(&text) else {
        return Vec::new();
    };
    let Some(payload) = payload.as_object() else {
        return Vec::new();
    };
    let mut linked = Vec::new();
    let mut seen = HashSet::new();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        let Some(specs) = payload.get(section).and_then(Json::as_object) else {
            continue;
        };
        for (dep_name, version) in specs {
            let Some(version) = version.as_str() else {
                continue;
            };
            let version = version.trim();
            if !version.starts_with("link:") {
                continue;
            }
            let dep_name = dep_name.trim();
            if dep_name.is_empty() {
                continue;
            }
            let Some(resolved) =
                resolve_entry_from_link_spec(version, dep_name, &repo_path, root, entries)
            else {
                continue;
            };
            if resolved.path == target.path || !seen.insert(resolved.path.clone()) {
                continue;
            }
            linked.push(resolved);
        }
    }
    linked
}

fn resolve_entry_from_link_spec(
    spec: &str,
    dep_name: &str,
    repo_path: &Path,
    root: &Path,
    entries: &[RepoEntry],
) -> Option<RepoEntry> {
    let link_target = spec.strip_prefix("link:").unwrap_or(spec).trim();
    if link_target.is_empty() {
        return None;
    }
    for entry in entries {
        if entry.repo_name() == dep_name
            || entry.path == dep_name
            || entry.path.ends_with(&format!("/{dep_name}"))
        {
            return Some(entry.clone());
        }
    }
    let candidate = repo_path.join(link_target);
    let resolved = candidate.canonicalize().ok()?;
    let relative = resolved
        .strip_prefix(root.canonicalize().unwrap_or_else(|_| root.to_path_buf()))
        .ok()?;
    let posix = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    entries.iter().find(|entry| entry.path == posix).cloned()
}

/// Read only the selected project configuration and workspace root for a
/// command; always pair this with the explicit `--config-dir` selection.
pub(crate) fn load_workspace(
    config_dir: Option<&str>,
    project_root: Option<&str>,
    cwd: &Path,
    change: super::super::WorkspaceChange<'_>,
) -> Result<(Settings, PathBuf, Vec<RepoEntry>, String), String> {
    let selected = crate::selection::selected_config(config_dir.map(Path::new))?;
    let settings = config::load_from_root(&selected.root)?;
    load_workspace_with(settings, &selected.root, project_root, cwd, change)
}

/// Branch-creation workspace load: also parse `project.tracker` and
/// `project.branch`, which status and checkout deliberately do not read.
pub(crate) fn load_branch_workspace(
    config_dir: Option<&str>,
    project_root: Option<&str>,
    cwd: &Path,
    change: super::super::WorkspaceChange<'_>,
) -> Result<(Settings, BranchSettings, PathBuf, Vec<RepoEntry>, String), String> {
    let selected = crate::selection::selected_config(config_dir.map(Path::new))?;
    load_branch_workspace_from(&selected, project_root, cwd, change)
}

/// Branch-creation workspace load for a folder already selected once.
pub(crate) fn load_branch_workspace_from(
    selected: &crate::selection::SelectedConfig,
    project_root: Option<&str>,
    cwd: &Path,
    change: super::super::WorkspaceChange<'_>,
) -> Result<(Settings, BranchSettings, PathBuf, Vec<RepoEntry>, String), String> {
    let (settings, branch) = config::load_branch_from_root(&selected.root)?;
    let (settings, root, entries, alias) =
        load_workspace_with(settings, &selected.root, project_root, cwd, change)?;
    Ok((settings, branch, root, entries, alias))
}

fn load_workspace_with(
    settings: Settings,
    settings_root: &Path,
    project_root: Option<&str>,
    cwd: &Path,
    change: super::super::WorkspaceChange<'_>,
) -> Result<(Settings, PathBuf, Vec<RepoEntry>, String), String> {
    let root = super::super::resolve_workspace_root(
        cwd,
        project_root,
        settings_root,
        &settings.repository_catalog,
        change,
    )?;
    let mut entries =
        catalog::load(&root, &settings.repository_catalog).map_err(|error| error.to_string())?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let alias = root_alias(&root, &settings);
    Ok((settings, root, entries, alias))
}

//! `kontor worktree add|list|remove`: child-repo worktrees below `.worktrees`.
//!
//! One module of the selected catalog per command; the workspace root and the
//! module's own checkout are never worktree targets. Shared branch creation,
//! catalog, scope, Git process and publication rules live one level up in
//! `super`.

mod add;
mod add_cleanup;
mod completion;
mod list;
mod remove;

use std::path::{Path, PathBuf};

use clap::ArgMatches;
use kontor_core::branch::TrackerKey;

use crate::output::ExitClass;

use super::catalog::RepoEntry;
use super::checkout::process::error;
use super::checkout::selection;
use super::config::{self, Settings};
use super::{catalog, jira, resolve_workspace_root};

pub(crate) use completion::{module_candidates, remove_candidates};

pub(super) const WORKTREES_DIR_NAME: &str = ".worktrees";

fn option(matches: &ArgMatches, name: &str) -> Option<String> {
    matches.try_get_one::<String>(name).ok().flatten().cloned()
}

pub(super) fn verbose(matches: &ArgMatches) -> bool {
    matches
        .try_get_one::<bool>("verbose")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false)
}

pub(crate) fn run(worktree_matches: &ArgMatches) -> ExitClass {
    let Some((name, matches)) = worktree_matches.subcommand() else {
        error("worktree needs a command, such as add, list or remove");
        return ExitClass::Local;
    };
    match name {
        "add" => add::run(matches),
        "list" => list::run_list(matches),
        "remove" => remove::run_remove(matches),
        other => {
            error(format!("unknown worktree command: {other}"));
            ExitClass::Local
        }
    }
}

pub(super) struct Workspace {
    pub settings: Settings,
    pub root: PathBuf,
    pub root_alias: String,
    pub entries: Vec<RepoEntry>,
}

pub(super) fn load_settings(
    config_dir: Option<&str>,
    project_root: Option<&str>,
    change: super::WorkspaceChange<'_>,
) -> Result<(Settings, PathBuf, String), String> {
    super::repo::current_dir()
        .map_err(str::to_owned)
        .and_then(|cwd| {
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
            Ok((settings, root, root_alias))
        })
}

pub(super) fn load_workspace(
    config_dir: Option<&str>,
    project_root: Option<&str>,
    change: super::WorkspaceChange<'_>,
) -> Result<Workspace, String> {
    let (settings, root, root_alias) = load_settings(config_dir, project_root, change)?;
    let mut entries = catalog::load(&root, &settings.repository_catalog)
        .map_err(|problem| problem.to_string())?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(Workspace {
        settings,
        root,
        root_alias,
        entries,
    })
}

pub(super) fn is_root_scope(token: &str, root_alias: &str) -> bool {
    token == root_alias || matches!(token, "root" | ".")
}

pub(super) fn refuse_superproject(raw_mod: &str, root_alias: &str) -> Result<(), ExitClass> {
    let token = raw_mod.trim();
    if !(is_root_scope(token, root_alias) || token == "all") {
        return Ok(());
    }
    error(format!(
        "Refusing the {} superproject as --mod ({}). A linked superproject worktree gets its own submodule object store, which hides commits from the canonical clone. Pass a module path from modules.yml, e.g. --mod <module>.",
        root_alias,
        jira::safe_text(token)
    ));
    Err(ExitClass::Unexpected)
}

pub(super) fn validate_module_token(raw: &str) -> Result<String, ExitClass> {
    let token = raw.trim();
    let bad = token.is_empty()
        || token.starts_with('-')
        || token.starts_with('/')
        || token.ends_with('/')
        || token.contains('\\')
        || token.chars().any(char::is_control)
        || token
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."));
    if bad {
        error(format!("Invalid --mod value: '{}'", jira::safe_text(token)));
        return Err(ExitClass::Unexpected);
    }
    Ok(token.to_owned())
}

pub(super) fn safe_module_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| {
            !part.is_empty() && !matches!(part, "." | ".." | ".git") && !part.starts_with('-')
        })
}

pub(super) fn safe_repo_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | ".." | ".git")
        && !name.starts_with('-')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

pub(super) fn module_root(entry: &RepoEntry, root: &Path) -> Result<PathBuf, ExitClass> {
    if entry.path == "." || !safe_module_path(&entry.path) || !safe_repo_name(entry.repo_name()) {
        error(format!(
            "Unsafe module path in catalog: {}",
            jira::safe_text(&entry.path)
        ));
        return Err(ExitClass::Unexpected);
    }
    let module_path = root.join(&entry.path);
    if std::fs::symlink_metadata(&module_path).is_ok() {
        let real = module_path.canonicalize().map_err(|_| {
            error(format!(
                "Module {} cannot be read from disk",
                jira::safe_text(&entry.path)
            ));
            ExitClass::Unexpected
        })?;
        let root_real = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if real == root_real || !real.starts_with(&root_real) {
            error(format!(
                "Refusing module {} outside the workspace root",
                jira::safe_text(&entry.path)
            ));
            return Err(ExitClass::Unexpected);
        }
        return Ok(real);
    }
    Ok(module_path)
}

pub(super) fn resolve_single_module(
    raw_mod: &str,
    entries: &[RepoEntry],
) -> Result<RepoEntry, ExitClass> {
    let token = validate_module_token(raw_mod)?;
    let selected = super::scope::resolve(&token, entries);
    if selected.is_empty() {
        error(format!("Scope not found: {}", jira::safe_text(&token)));
        return Err(ExitClass::Unexpected);
    }
    if selected.len() != 1 {
        error(format!(
            "--mod must name exactly one module; {} selects {}. Pass a single catalog path, e.g. --mod <module>.",
            jira::safe_text(&token),
            selected.len()
        ));
        return Err(ExitClass::Unexpected);
    }
    Ok(selected.into_iter().next().expect("one module"))
}

pub(super) fn resolve_list_entries(
    raw_mod: Option<&str>,
    entries: &[RepoEntry],
    root_alias: &str,
) -> Result<Vec<RepoEntry>, ExitClass> {
    let Some(raw_mod) = raw_mod else {
        return Ok(entries.to_vec());
    };
    let token = raw_mod.trim();
    if token == "all" || is_root_scope(token, root_alias) {
        return Ok(entries.to_vec());
    }
    let token = validate_module_token(token)?;
    let selected = super::scope::resolve(&token, entries);
    if selected.is_empty() {
        error(format!("Scope not found: {}", jira::safe_text(&token)));
        return Err(ExitClass::Unexpected);
    }
    Ok(selected)
}

pub(super) fn project_key_from_settings(settings: &Settings) -> Result<String, String> {
    let Some(key) = settings.project_key.as_deref() else {
        return Err("project.key is missing".to_owned());
    };
    let valid = TrackerKey::parse(&format!("{key}-1"))
        .map(|parsed| {
            parsed
                .as_str()
                .split_once('-')
                .is_some_and(|(project, _)| project == key)
        })
        .unwrap_or(false);
    if !valid {
        return Err("invalid project.key".to_owned());
    }
    Ok(key.to_owned())
}

/// Parse an exact configured `<PROJECT>-<digits>` issue key, rejecting every
/// traversal, leading-dash and control-character spelling. Returns the
/// normalized key and its lowercase folder slug.
pub(super) fn parse_issue(raw: &str, project_key: &str) -> Option<(String, String)> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let trimmed = raw.trim();
    let (prefix, digits) = trimmed.split_once('-')?;
    if !prefix.eq_ignore_ascii_case(project_key)
        || digits.is_empty()
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let key = format!("{project_key}-{digits}");
    let slug = key.to_ascii_lowercase();
    Some((key, slug))
}

/// Parse the `remove` positional: a configured Jira key (normalized to its
/// folder slug) or an already-safe free-form worktree slug such as `cat-99`.
/// Anything that could name another path or carry control characters is
/// refused instead of being silently rewritten into someone else's worktree.
pub(super) fn parse_removal_slug(raw: &str, project_key: &str) -> Option<String> {
    if let Some((_, slug)) = parse_issue(raw, project_key) {
        return Some(slug);
    }
    if raw.chars().any(char::is_control) {
        return None;
    }
    let trimmed = raw.trim();
    let safe = !trimmed.is_empty()
        && trimmed.len() <= 100
        && trimmed
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
        && trimmed.starts_with(|character: char| character.is_ascii_alphanumeric())
        && trimmed.ends_with(|character: char| character.is_ascii_alphanumeric())
        && !trimmed.contains("--");
    safe.then(|| trimmed.to_ascii_lowercase())
}

pub(super) fn worktrees_root(root: &Path) -> PathBuf {
    root.join(WORKTREES_DIR_NAME)
}

pub(super) fn refuse_if_existing_path(path: &Path) -> Result<(), ExitClass> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            let suffix = if meta.file_type().is_symlink() {
                " (symlink)"
            } else {
                ""
            };
            error(format!(
                "Refusing to reuse existing path: {} already exists{}",
                path.display(),
                suffix
            ));
            Err(ExitClass::Unexpected)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            error(format!("Cannot inspect target path: {}", path.display()));
            Err(ExitClass::Unexpected)
        }
    }
}

pub(super) fn check_plain_directory(path: &Path, repair: bool) -> Result<bool, ExitClass> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(true),
        Ok(meta) => {
            let kind = if meta.file_type().is_symlink() {
                "symlink"
            } else {
                "not a directory"
            };
            error(format!("Refusing to use {}: {}", path.display(), kind));
            Err(ExitClass::Unexpected)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => {
            if repair {
                error(format!("Cannot inspect {}", path.display()));
                Err(ExitClass::Unexpected)
            } else {
                Ok(false)
            }
        }
    }
}

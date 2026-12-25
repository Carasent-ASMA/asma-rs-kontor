//! Command options and repository target resolution for `kontor git commit`.

use std::path::{Path, PathBuf};

use clap::ArgMatches;

use super::super::catalog::RepoEntry;
use super::super::config::Settings;
use super::super::repo;

fn option(matches: &ArgMatches, name: &str) -> Option<String> {
    matches.try_get_one::<String>(name).ok().flatten().cloned()
}

fn repo_option(git_matches: &ArgMatches, matches: &ArgMatches) -> Option<String> {
    option(matches, "repo")
        .or_else(|| option(git_matches, "repo"))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Default)]
pub(super) struct Options {
    pub(super) message: Option<String>,
    pub(super) include_unstaged: bool,
    pub(super) include_untracked: bool,
    pub(super) push: bool,
    pub(super) create_pr: bool,
    pub(super) draft: bool,
    pub(super) pr_title: Option<String>,
    pub(super) pr_body: Option<String>,
    pub(super) force: bool,
    pub(super) transition: Option<String>,
    pub(super) allow_protected_push: bool,
    pub(super) without_attestation: bool,
    pub(super) skip_jira_key: bool,
    pub(super) force_release: bool,
    pub(super) skip_build: bool,
    pub(super) dry_run: bool,
    pub(super) verbose: bool,
    pub(super) show_commands: bool,
    pub(super) repo: Option<String>,
    pub(super) config_dir: Option<String>,
    pub(super) project_root: Option<String>,
    pub(super) state_root: Option<String>,
}

pub(super) fn parse_options(git_matches: &ArgMatches, matches: &ArgMatches) -> Options {
    Options {
        message: option(matches, "message"),
        include_unstaged: matches.get_flag("include_unstaged"),
        include_untracked: matches.get_flag("include_untracked"),
        push: matches.get_flag("push"),
        create_pr: matches.get_flag("create_pr"),
        draft: matches.get_flag("draft"),
        pr_title: option(matches, "pr_title"),
        pr_body: option(matches, "pr_body"),
        force: matches.get_flag("force"),
        transition: option(matches, "transition"),
        allow_protected_push: matches.get_flag("allow_protected_push"),
        without_attestation: matches.get_flag("without_attestation"),
        skip_jira_key: matches.get_flag("skip_jira_key"),
        force_release: matches.get_flag("force_release"),
        skip_build: matches.get_flag("skip_build"),
        dry_run: matches.get_flag("dry_run"),
        verbose: matches.get_flag("verbose"),
        show_commands: matches.get_flag("show_commands"),
        repo: repo_option(git_matches, matches),
        config_dir: option(matches, "config_dir"),
        project_root: option(matches, "project_root"),
        state_root: option(matches, "state_root")
            .or_else(|| option(git_matches, "state_root"))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    }
}

#[derive(Debug, Clone)]
pub(super) struct Target {
    pub(super) label: String,
    pub(super) path: PathBuf,
}

fn label_for_repo(path: &Path, root: &Path, root_alias: &str, entries: &[RepoEntry]) -> String {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if path == canonical_root {
        return root_alias.to_owned();
    }
    for entry in entries {
        let expected = if entry.path == "." {
            canonical_root.clone()
        } else {
            let joined = root.join(&entry.path);
            joined.canonicalize().unwrap_or(joined)
        };
        if expected == path || repo::same_repository(&expected, path) {
            return entry.path.clone();
        }
    }
    if let Ok(relative) = path.strip_prefix(&canonical_root) {
        let posix = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !posix.is_empty() {
            return posix;
        }
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub(super) fn resolve_repository(
    repo_option: Option<&str>,
    cwd: &Path,
    root: &Path,
    entries: &[RepoEntry],
    root_alias: &str,
    settings: &Settings,
) -> Result<Target, String> {
    let cwd_toplevel = repo::git_toplevel(cwd);
    if let Some(requested) = repo_option {
        if matches!(requested, "all" | "*") {
            return Err(format!(
                "Repository '{requested}' is not supported: kontor git commit changes one repository at a time"
            ));
        }
        if let Ok((label, expected, entry)) =
            repo::resolve_target(requested, root, entries, root_alias, settings)
        {
            let path = repo::resolve_current_folder_repo(cwd, expected, entry.as_ref());
            return Ok(Target { label, path });
        }
        let candidate = if Path::new(requested).is_absolute() {
            PathBuf::from(requested)
        } else {
            cwd.join(requested)
        };
        if candidate.is_dir() {
            let canonical = candidate
                .canonicalize()
                .unwrap_or_else(|_| candidate.clone());
            if let Some(top) = repo::git_toplevel(&candidate) {
                let top = top.canonicalize().unwrap_or(top);
                if top == canonical {
                    let label = label_for_repo(&top, root, root_alias, entries);
                    return Ok(Target { label, path: top });
                }
            }
        }
        return Err(format!("Submodule not found (or ambiguous): {requested}"));
    }
    if let Some(top) = cwd_toplevel {
        if let Some(scope) = repo::infer_branch_scope(root, entries, root_alias, cwd)
            && let Ok((label, expected, entry)) =
                repo::resolve_target(&scope, root, entries, root_alias, settings)
        {
            let path = repo::resolve_current_folder_repo(cwd, expected, entry.as_ref());
            if repo::same_repository(&path, &top) {
                return Ok(Target { label, path });
            }
        }
        let label = label_for_repo(&top, root, root_alias, entries);
        return Ok(Target { label, path: top });
    }
    Err(
        "Missing commit target context\nUse: kontor git --repo <context> commit ... or run inside a repository"
            .to_owned(),
    )
}

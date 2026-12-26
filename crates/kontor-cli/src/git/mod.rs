//! `kontor git`: human-facing local Git commands with no tool, route or realm.
//!
//! The group is declared in the shared clap command tree and dispatched before
//! any credential or connection exists. `status` reads the explicitly selected
//! project configuration and the workspace repository catalog, then reports
//! the same workspace truth as the present project CLI with bounded Git
//! concurrency and optional index locks disabled.

mod base;
mod branch;
mod catalog;
pub(crate) mod checkout;
pub(crate) mod commit;
mod completion;
pub(crate) mod config;
mod gh;
mod gitcmd;
mod jira;
mod merge_facts;
mod merge_pr;
mod name;
mod pointer_fix;
mod pointer_targets;
mod pointer_tracker;
mod pointers;
mod prune;
mod prune_refs;
mod publication;
mod pull;
mod render;
mod repo;
mod scope;
mod status;
mod sync;
mod sync_clone;
mod sync_exec;
mod sync_lock;
mod synccheck;
mod workspace;
mod worktree;

pub(crate) use config::{
    BranchSettings, CommitMessageSettings, commit_message_settings, valid_relative_path,
};

use std::collections::BTreeSet;
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::ArgMatches;

use crate::output::{self, ExitClass};
use status::{CollectContext, CollectFailure, RepoStatus};

const CLEAR_SCREEN: &str = "\x1b[2J\x1b[H";

pub(crate) fn capture_completion_context() {
    checkout::capture_completion_context();
}

pub(crate) fn completion_config_dir() -> Option<String> {
    checkout::completion_config_dir()
}

pub(crate) fn checkout_completion_candidates() -> Vec<clap_complete::engine::CompletionCandidate> {
    checkout::completion_candidates()
}

pub(crate) fn repo_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let Some((_settings, _branch, _root, entries, alias)) =
        checkout::selection::completion_load_branch_workspace()
    else {
        return Vec::new();
    };
    let mut values = BTreeSet::new();
    values.insert(alias);
    values.insert("root".to_owned());
    for entry in entries {
        if entry.path != "." {
            values.insert(entry.path.clone());
        }
        if entry.repo_name() != "." && !entry.repo_name().is_empty() {
            values.insert(entry.repo_name().to_owned());
        }
    }
    let needle = current.to_ascii_lowercase();
    values
        .into_iter()
        .filter(|value| value.to_ascii_lowercase().contains(&needle))
        .map(clap_complete::engine::CompletionCandidate::new)
        .collect()
}

pub(crate) fn scope_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    completion::scope_candidates(current)
}

pub(crate) fn remote_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    completion::remote_candidates(current)
}

pub(crate) fn run_sync(sync_matches: &ArgMatches) -> ExitClass {
    sync::run_top_level(sync_matches)
}

pub(crate) fn branch_issue_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    jira::issue_candidates(current)
}

pub(crate) fn branch_type_completion() -> Vec<clap_complete::engine::CompletionCandidate> {
    branch::branch_type_candidates()
}

pub(crate) fn branch_hotpatch_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    branch::hotpatch_version_candidates(current)
}

pub(crate) fn commit_transition_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    let context = checkout::selection::completion_context();
    let Some((settings, branch_config, root, entries, alias)) =
        checkout::selection::completion_load_branch_workspace()
    else {
        return Vec::new();
    };
    let Ok(cwd) = std::env::current_dir().map(|path| path.canonicalize().unwrap_or(path)) else {
        return Vec::new();
    };
    let Ok((_, path)) = commit::resolve_location(
        context.repo.as_deref(),
        &cwd,
        &root,
        &entries,
        &alias,
        &settings,
    ) else {
        return Vec::new();
    };
    let Some(branch) = commit::current_branch_for(&path, false) else {
        return Vec::new();
    };
    let Some(project_key) = branch_config
        .tracker_project_key
        .clone()
        .or_else(|| settings.project_key.clone())
    else {
        return Vec::new();
    };
    let Some(key) = crate::jira::issue_key_in_branch(&branch, &project_key) else {
        return Vec::new();
    };
    crate::jira::transition_candidates_for(context.config_dir.as_deref(), &key, current)
}

pub(crate) fn worktree_issue_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    jira::issue_candidates(current)
}

pub(crate) fn worktree_remove_completion(
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::engine::CompletionCandidate> {
    worktree::remove_candidates(current)
}

pub(crate) fn worktree_module_completion() -> Vec<clap_complete::engine::CompletionCandidate> {
    worktree::module_candidates()
}

pub(crate) fn run_worktree(worktree_matches: &ArgMatches) -> ExitClass {
    worktree::run(worktree_matches)
}

pub(crate) fn run_acp(matches: &ArgMatches, upr: bool) -> ExitClass {
    commit::run_acp(matches, upr)
}

pub(crate) fn run(git_matches: &ArgMatches) -> ExitClass {
    let Some((name, status_matches)) = git_matches.subcommand() else {
        output::note("git needs a command, such as status");
        return ExitClass::Local;
    };
    if name == "checkout" {
        if status_matches.get_flag("create_branch") {
            return branch::run_checkout_create(git_matches, status_matches);
        }
        if branch::checkout_uses_branch_options(status_matches) {
            output::note(branch::checkout_branch_options_error(status_matches));
            return ExitClass::Local;
        }
        return checkout::run(git_matches, status_matches);
    }
    if name == "branch" {
        let Some((sub, sub_matches)) = status_matches.subcommand() else {
            output::note("branch needs a command, such as create or list");
            return ExitClass::Local;
        };
        return match sub {
            "create" => branch::run_branch_create(git_matches, sub_matches),
            "list" => branch::run_branch_list(git_matches, sub_matches),
            other => {
                output::note(format!("unknown git branch command: {other}"));
                ExitClass::Local
            }
        };
    }
    if name == "commit" {
        return commit::run(git_matches, status_matches);
    }
    if name == "merge-pr" {
        return merge_pr::run(git_matches, status_matches);
    }
    if name == "init" {
        return sync::run_git_init(git_matches, status_matches);
    }
    if name == "pull" {
        return pull::run(git_matches, status_matches);
    }
    if name == "prune-branches" {
        return prune::run_command(git_matches, status_matches);
    }
    if name == "verify-pointers" || name == "verify-pointer" {
        return pointers::run(git_matches, status_matches);
    }
    if name == "sync-check" {
        return synccheck::run(git_matches, status_matches);
    }
    if name != "status" {
        output::note(format!("unknown git command: {name}"));
        return ExitClass::Local;
    }
    let full = status_matches.get_flag("full");
    let show_all = status_matches.get_flag("all");
    let as_json = status_matches.get_flag("json");
    let deep = status_matches.get_flag("deep");
    let watch = status_matches.get_flag("watch");
    if watch && as_json {
        output::note("--watch and --json cannot be combined");
        return ExitClass::Local;
    }
    let config_dir = status_matches
        .get_one::<String>("config_dir")
        .map(String::as_str);
    let project_root = status_matches
        .get_one::<String>("project_root")
        .map(String::as_str);
    let repo = status_matches
        .get_one::<String>("repo")
        .or_else(|| git_matches.get_one::<String>("repo"))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());

    let selected = match crate::selection::selected_config(config_dir.map(Path::new)) {
        Ok(selected) => selected,
        Err(problem) => {
            output::note(problem);
            return ExitClass::Local;
        }
    };
    let settings = match config::load_from_root(&selected.root) {
        Ok(settings) => settings,
        Err(problem) => {
            output::note(problem);
            return ExitClass::Local;
        }
    };
    let cwd = match std::env::current_dir().and_then(|path| path.canonicalize()) {
        Ok(path) => path,
        Err(_) => {
            output::note("the current folder cannot be read");
            return ExitClass::Local;
        }
    };
    let root = match resolve_workspace_root(
        &cwd,
        project_root,
        &selected.root,
        &settings.repository_catalog,
        WorkspaceChange::Read,
    ) {
        Ok(root) => root,
        Err(problem) => {
            output::note(problem);
            return ExitClass::Local;
        }
    };
    let entries = match catalog::load(&root, &settings.repository_catalog) {
        Ok(entries) => entries,
        Err(problem) => {
            output::note(problem);
            return ExitClass::Local;
        }
    };
    let root_alias = match settings.root_alias.as_deref() {
        Some(alias) => alias.to_owned(),
        None => match root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        {
            Some(name) if !name.is_empty() => name,
            _ => {
                output::note("the workspace root folder has no usable name");
                return ExitClass::Local;
            }
        },
    };
    let scope = match repo {
        Some(repo) => Some(repo),
        None => scope::infer_from_cwd(&root, &entries, &root_alias),
    };
    let context = CollectContext::new(
        root.clone(),
        root_alias.clone(),
        settings.worktree_root.clone(),
    );
    let collect = || match status::collect_for_scope(&context, &entries, scope.as_deref(), deep) {
        Ok(statuses) => Ok(statuses),
        Err(CollectFailure::ScopeNotFound(scope)) => {
            output::note(format!("Scope not found: {scope}"));
            Err(ExitClass::Unexpected)
        }
    };

    if watch {
        return watch_loop(&collect, &root, &root_alias, full, show_all);
    }
    let statuses = match collect() {
        Ok(statuses) => statuses,
        Err(class) => return class,
    };
    if as_json {
        return output::emit_plain(&render::render_json(&statuses));
    }
    let tree = render::render_tree(&root, &statuses, &root_alias, full, show_all);
    let actionable = statuses.iter().any(RepoStatus::actionable);
    let class = output::emit_plain(&tree);
    if class != ExitClass::Success {
        return class;
    }
    if actionable {
        ExitClass::Attention
    } else {
        ExitClass::Success
    }
}

fn watch_loop(
    collect: &dyn Fn() -> Result<Vec<RepoStatus>, ExitClass>,
    root: &Path,
    root_alias: &str,
    full: bool,
    show_all: bool,
) -> ExitClass {
    let stop = Arc::new(AtomicBool::new(false));
    let signal_stop = Arc::clone(&stop);
    std::thread::spawn(move || {
        if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            && runtime.block_on(tokio::signal::ctrl_c()).is_ok()
        {
            signal_stop.store(true, Ordering::SeqCst);
        }
    });
    let terminal = std::io::stdout().is_terminal();
    let mut first = true;
    loop {
        let statuses = match collect() {
            Ok(statuses) => statuses,
            Err(class) => return class,
        };
        if terminal || first {
            let tree = render::render_tree(root, &statuses, root_alias, full, show_all);
            let class = if terminal {
                let mut frame = String::with_capacity(CLEAR_SCREEN.len() + tree.len());
                frame.push_str(CLEAR_SCREEN);
                frame.push_str(&tree);
                output::emit_plain(&frame)
            } else {
                output::emit_plain(tree.strip_suffix('\n').unwrap_or(&tree))
            };
            if class != ExitClass::Success {
                return class;
            }
            first = false;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if stop.load(Ordering::SeqCst) {
                return ExitClass::Success;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if stop.load(Ordering::SeqCst) {
            return ExitClass::Success;
        }
    }
}

/// What a command does to the workspace it selects.
#[derive(Debug, Clone, Copy)]
pub(crate) enum WorkspaceChange<'a> {
    Read,
    WholeWorkspace,
    Change(Option<&'a str>),
}

/// The nearest ancestor of `start` that holds the workspace repository catalog.
pub(crate) fn workspace_root_upward(start: &Path, repository_catalog: &str) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|candidate| candidate.join(repository_catalog).is_file())
        .map(Path::to_path_buf)
}

pub(crate) fn resolve_workspace_root(
    cwd: &Path,
    project_root: Option<&str>,
    settings_root: &Path,
    repository_catalog: &str,
    change: WorkspaceChange<'_>,
) -> Result<PathBuf, String> {
    if let Some(project_root) = project_root {
        let path = Path::new(project_root);
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        let resolved = candidate.canonicalize().map_err(|_| {
            format!(
                "--project-root does not exist or cannot be read: {}",
                path.display()
            )
        })?;
        if !resolved.is_dir() {
            return Err(format!(
                "--project-root is not a directory: {}",
                path.display()
            ));
        }
        return Ok(resolved);
    }
    if let Some(root) = workspace_root_upward(cwd, repository_catalog) {
        return Ok(root);
    }
    if let Some(root) = workspace_root_upward(settings_root, repository_catalog) {
        let allowed = match change {
            WorkspaceChange::Read | WorkspaceChange::WholeWorkspace => true,
            WorkspaceChange::Change(target) => target.is_some_and(|value| !value.trim().is_empty()),
        };
        if !allowed {
            return Err(
                "the workspace comes from the selected config folder; pass --repo or a scope to choose the repository"
                    .to_owned(),
            );
        }
        return Ok(root);
    }
    Err(format!(
        "no folder with {repository_catalog} found from {}",
        cwd.display()
    ))
}

//! `kontor worktree list`: inspect child worktrees below `.worktrees`.

use std::fs;
use std::path::{Path, PathBuf};

use clap::ArgMatches;

use crate::output::ExitClass;

use super::super::checkout::process::{self, error, say};
use super::super::gitcmd;
use super::{load_workspace, option, resolve_list_entries, verbose, worktrees_root};

pub(super) struct WorktreeRecord {
    pub path: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub locked: Option<Option<String>>,
    pub prunable: bool,
}

pub(super) fn parse_worktree_porcelain(output: &str) -> Vec<WorktreeRecord> {
    let mut records = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut head = String::new();
    let mut branch: Option<String> = None;
    let mut locked: Option<Option<String>> = None;
    let mut prunable = false;
    let mut flush = |path: &mut Option<PathBuf>,
                     head: &mut String,
                     branch: &mut Option<String>,
                     locked: &mut Option<Option<String>>,
                     prunable: &mut bool| {
        if let Some(path) = path.take() {
            records.push(WorktreeRecord {
                path,
                head: std::mem::take(head),
                branch: branch.take(),
                locked: locked.take(),
                prunable: *prunable,
            });
            *prunable = false;
        }
    };
    for line in output.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            flush(
                &mut path,
                &mut head,
                &mut branch,
                &mut locked,
                &mut prunable,
            );
            continue;
        }
        if let Some(value) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(value));
        } else if let Some(value) = line.strip_prefix("HEAD ") {
            head = value.trim().to_owned();
        } else if let Some(value) = line.strip_prefix("branch ") {
            branch = Some(
                value
                    .trim()
                    .strip_prefix("refs/heads/")
                    .unwrap_or(value.trim())
                    .to_owned(),
            );
        } else if let Some(value) = line.strip_prefix("locked") {
            let reason = value.trim().to_owned();
            locked = Some((!reason.is_empty()).then_some(reason));
        } else if line.starts_with("prunable") {
            prunable = true;
        }
    }
    records
}

pub(super) fn is_under(path: &Path, parent: &Path) -> bool {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    resolved.starts_with(&parent)
}

pub(super) fn list_records(canonical: &Path, verbose: bool) -> Option<Vec<WorktreeRecord>> {
    let result = process::read_git(canonical, &["worktree", "list", "--porcelain"], verbose);
    result
        .success()
        .then(|| parse_worktree_porcelain(&result.stdout))
}

/// List worktrees while recovering from a failed or interrupted add. This
/// read must finish after Ctrl+C so an own worktree is not mistaken for a
/// foreign one.
pub(super) fn list_records_for_recovery(canonical: &Path) -> Option<Vec<WorktreeRecord>> {
    let output = gitcmd::worktree_stdout(canonical, &["worktree", "list", "--porcelain"])?;
    Some(parse_worktree_porcelain(&output))
}

pub(super) fn run_list(matches: &ArgMatches) -> ExitClass {
    process::install_interrupt_handler();
    let raw_mod = option(matches, "mod");
    let verbose = verbose(matches);
    let config_dir = option(matches, "config_dir");
    let project_root = option(matches, "project_root");
    let workspace = match load_workspace(
        config_dir.as_deref(),
        project_root.as_deref(),
        super::super::WorkspaceChange::Read,
    ) {
        Ok(workspace) => workspace,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let selected = match resolve_list_entries(
        raw_mod.as_deref(),
        &workspace.entries,
        &workspace.root_alias,
    ) {
        Ok(entries) => entries,
        Err(class) => return class,
    };
    let root_worktrees = worktrees_root(&workspace.root);
    let mut total = 0_usize;
    for entry in selected {
        let canonical = match super::module_root(&entry, &workspace.root) {
            Ok(path) => path,
            Err(class) => return class,
        };
        if !(canonical.join(".git").exists()) {
            continue;
        }
        let Some(records) = list_records(&canonical, verbose) else {
            if process::interrupted() {
                error("Worktree listing interrupted");
                return ExitClass::Code(130);
            }
            continue;
        };
        for record in records {
            if !is_under(&record.path, &root_worktrees) {
                continue;
            }
            total += 1;
            let branch = record.branch.as_deref().unwrap_or("detached");
            let short: String = record.head.chars().take(12).collect();
            let gone = !fs::symlink_metadata(&record.path).is_ok_and(|meta| meta.is_dir());
            let folder = if gone {
                format!("{} (gone)", record.path.display())
            } else {
                record.path.display().to_string()
            };
            say(format!("{}  {}  {}  {}", entry.path, branch, short, folder));
        }
    }
    if total == 0 {
        say("No child worktrees found");
        return ExitClass::Success;
    }
    say(format!("{total} child worktree(s)"));
    ExitClass::Success
}

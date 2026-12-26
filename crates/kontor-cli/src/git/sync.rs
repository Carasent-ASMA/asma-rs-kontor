//! `kontor sync` and `kontor git init`: clone missing modules and fast-forward
//! clean checkouts without losing local work.

use std::path::Path;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::catalog::RepoEntry;
use super::checkout::process::{self, say};
use super::sync_exec::{describe, execute_one, interrupted_result};
use super::workspace::{self, Location};

pub(crate) const CLONE: &str = "clone";
pub(crate) const FAST_FORWARD: &str = "fast-forward";
pub(crate) const SKIP: &str = "skip";

const DEFAULT_JOBS: u64 = 4;
struct SyncOptions {
    jobs: u64,
    dry_run: bool,
    force_drop: bool,
    config_dir: Option<String>,
    project_root: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SyncPlan {
    pub action: &'static str,
    pub reason: String,
    pub drops_local_changes: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SyncResult {
    pub path: String,
    pub action: &'static str,
    pub ok: bool,
    pub detail: String,
    pub interrupted: bool,
}

pub(crate) fn plan_repo_sync(root: &Path, entry: &RepoEntry, force_drop: bool) -> SyncPlan {
    let path = match workspace::checked_module_path(root, &entry.path) {
        Ok(path) => path,
        Err(reason) => {
            return SyncPlan {
                action: SKIP,
                reason,
                drops_local_changes: false,
            };
        }
    };
    let location = workspace::classify_module(&path);
    if matches!(location, Location::Missing | Location::Empty) {
        return SyncPlan {
            action: CLONE,
            reason: String::new(),
            drops_local_changes: false,
        };
    }
    if let Location::Unsafe(reason) = location {
        return SyncPlan {
            action: SKIP,
            reason,
            drops_local_changes: false,
        };
    }
    if matches!(location, Location::OwnedOther) {
        return SyncPlan {
            action: SKIP,
            reason: "path is owned by another repository".to_owned(),
            drops_local_changes: false,
        };
    }
    if matches!(location, Location::NotRepo) {
        return SyncPlan {
            action: SKIP,
            reason: "not a git checkout".to_owned(),
            drops_local_changes: false,
        };
    }
    let branch = process::read_git(&path, &["rev-parse", "--abbrev-ref", "HEAD"], false);
    if !branch.success() {
        return SyncPlan {
            action: SKIP,
            reason: "cannot resolve HEAD".to_owned(),
            drops_local_changes: false,
        };
    }
    let branch = branch.stdout.trim().to_owned();
    if branch.is_empty() {
        return SyncPlan {
            action: SKIP,
            reason: "cannot resolve HEAD".to_owned(),
            drops_local_changes: false,
        };
    }
    if branch == "HEAD" {
        return SyncPlan {
            action: SKIP,
            reason: "detached HEAD".to_owned(),
            drops_local_changes: false,
        };
    }
    if branch != entry.branch {
        return SyncPlan {
            action: SKIP,
            reason: format!("on branch {branch}"),
            drops_local_changes: false,
        };
    }
    if force_drop {
        match super::sync_lock::is_linked_worktree(&path) {
            Ok(true) => {
                return SyncPlan {
                    action: SKIP,
                    reason: "linked worktree".to_owned(),
                    drops_local_changes: false,
                };
            }
            Ok(false) => {}
            Err(reason) => {
                return SyncPlan {
                    action: SKIP,
                    reason,
                    drops_local_changes: false,
                };
            }
        }
    }
    let status = process::read_git(&path, &["status", "--porcelain"], false);
    if !status.success() {
        return SyncPlan {
            action: SKIP,
            reason: "git status failed".to_owned(),
            drops_local_changes: false,
        };
    }
    let drops_local_changes = !status.stdout.trim().is_empty();
    if drops_local_changes && !force_drop {
        return SyncPlan {
            action: SKIP,
            reason: "uncommitted changes".to_owned(),
            drops_local_changes: false,
        };
    }
    SyncPlan {
        action: FAST_FORWARD,
        reason: String::new(),
        drops_local_changes,
    }
}

fn execute_sync(scope: Option<String>, options: SyncOptions, infer: bool) -> ExitClass {
    process::install_interrupt_handler();
    let workspace = match workspace::load_workspace(
        options.config_dir.as_deref(),
        options.project_root.as_deref(),
        super::WorkspaceChange::WholeWorkspace,
    ) {
        Ok(workspace) => workspace,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Local;
        }
    };
    let entries = match workspace::load_catalog_strict(&workspace) {
        Ok(entries) => entries,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Unexpected;
        }
    };
    let mut scope = scope;
    if infer && scope.is_none() {
        let cwd = std::env::current_dir()
            .and_then(|path| path.canonicalize())
            .unwrap_or_else(|_| workspace.root.clone());
        scope = workspace::infer_scope(&workspace, &entries, &cwd);
    }
    let entries = match scope.as_deref() {
        None => entries,
        Some("all") => entries,
        Some(value) if workspace::is_root_scope(value, &workspace.root_alias) => entries,
        Some(value) => {
            let registry = workspace::load_registry(&workspace);
            let selected = workspace::resolve_scope(value, &entries, registry.as_ref());
            if selected.is_empty() {
                process::error(format!("Scope not found: {value}"));
                return ExitClass::Unexpected;
            }
            selected
        }
    };
    if entries.is_empty() {
        say("No modules found to sync");
        return ExitClass::Success;
    }
    let plans = workspace::parallel_map(&entries, options.jobs, |_, entry| {
        plan_repo_sync(&workspace.root, entry, options.force_drop)
    });
    if process::interrupted() {
        process::error("Sync interrupted");
        return ExitClass::Code(130);
    }
    let mut planned: Vec<(&RepoEntry, SyncPlan)> = Vec::with_capacity(entries.len());
    for (entry, plan) in entries.iter().zip(plans) {
        let Some(plan) = plan else {
            process::error("Sync interrupted");
            return ExitClass::Code(130);
        };
        planned.push((entry, plan));
    }
    let clones = planned
        .iter()
        .filter(|(_, plan)| plan.action == CLONE)
        .count();
    let forwards = planned
        .iter()
        .filter(|(_, plan)| plan.action == FAST_FORWARD)
        .count();
    let skips = planned.len() - clones - forwards;
    let workers = options.jobs.max(1).min(planned.len() as u64);
    say(format!(
        "Sync plan: modules={} clone={clones} fast-forward={forwards} skip={skips} jobs={workers}",
        planned.len()
    ));
    if options.dry_run {
        for (entry, plan) in &planned {
            say(describe(entry, plan));
        }
        say("Dry run complete");
        return ExitClass::Success;
    }
    let raw_results = workspace::parallel_map(&entries, options.jobs, |index, entry| {
        let plan = &planned[index].1;
        execute_one(&workspace.root, entry, plan)
    });
    let results: Vec<SyncResult> = raw_results
        .into_iter()
        .enumerate()
        .map(|(index, result)| {
            result.unwrap_or_else(|| {
                interrupted_result(&entries[index].path, planned[index].1.action)
            })
        })
        .collect();
    let failures: Vec<&SyncResult> = results.iter().filter(|result| !result.ok).collect();
    for result in &results {
        if !result.ok {
            continue;
        }
        if result.action == SKIP {
            say(format!("skip {}: {}", result.path, result.detail));
        } else {
            say(format!(
                "{} {}: {}",
                result.action, result.path, result.detail
            ));
        }
    }
    for result in failures.iter().take(10) {
        say(format!("{}: {}", result.path, result.detail));
    }
    if failures.len() > 10 {
        say(format!(
            "...and {} more failed module(s)",
            failures.len() - 10
        ));
    }
    if results.iter().any(|result| result.interrupted) || process::interrupted() {
        process::error("Sync interrupted");
        return ExitClass::Code(130);
    }
    if !failures.is_empty() {
        process::error(format!(
            "Sync failed ({}/{})",
            failures.len(),
            results.len()
        ));
        return ExitClass::Unexpected;
    }
    say(format!(
        "Sync complete ({}/{})",
        results.len(),
        results.len()
    ));
    ExitClass::Success
}

pub(crate) fn run_top_level(matches: &ArgMatches) -> ExitClass {
    let options = SyncOptions {
        jobs: matches
            .get_one::<u64>("jobs")
            .copied()
            .unwrap_or(DEFAULT_JOBS),
        dry_run: matches.get_flag("dry_run"),
        force_drop: matches.get_flag("force_drop"),
        config_dir: workspace::option(matches, "config_dir"),
        project_root: workspace::option(matches, "project_root"),
    };
    execute_sync(workspace::option(matches, "scope"), options, false)
}

pub(crate) fn run_git_init(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    if matches.get_flag("remote") {
        say("--remote is a no-op: sync always targets the catalog branch");
    }
    if matches.get_flag("no_recursive") {
        say("--no-recursive is a no-op: the catalog has no nested modules");
    }
    let options = SyncOptions {
        jobs: matches
            .get_one::<u64>("jobs")
            .copied()
            .unwrap_or(DEFAULT_JOBS),
        dry_run: matches.get_flag("dry_run"),
        force_drop: matches.get_flag("force_drop"),
        config_dir: workspace::option(matches, "config_dir"),
        project_root: workspace::option(matches, "project_root"),
    };
    let scope = workspace::option(matches, "scope")
        .or_else(|| workspace::repo_option(git_matches, matches));
    execute_sync(scope, options, true)
}

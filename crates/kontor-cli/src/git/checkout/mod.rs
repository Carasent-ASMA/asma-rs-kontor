//! `kontor git checkout`: switch workspace repositories without losing work.
//!
//! Every preflight check runs before the first write, safe-carry stores each
//! repository's changes under a unique message and applies it by object id,
//! cleanup runs even after Ctrl+C, and never more than eight Git processes
//! change files at once.

pub(crate) mod process;
pub(crate) mod selection;
mod stash;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use clap::ArgMatches;

use crate::output::ExitClass;

use selection::{ChosenRepo, ScopeKind};
use stash::SavedStash;

use process::{display_command, error, say};

pub(crate) fn capture_completion_context() {
    selection::capture_completion_context();
}

pub(crate) fn completion_config_dir() -> Option<String> {
    selection::completion_context().config_dir
}

pub(crate) fn completion_candidates() -> Vec<clap_complete::engine::CompletionCandidate> {
    selection::completion_candidates()
}

const MAX_WRITERS: usize = 8;
const DEFAULT_JOBS: u64 = 40;
const REMOTE: &str = "origin";

struct Options {
    target_branch: String,
    fallback_branch: Option<String>,
    jobs: u64,
    latest: bool,
    no_latest: bool,
    force_drop: bool,
    safe_carry: bool,
    dry_run: bool,
    verbose: bool,
    config_dir: Option<String>,
    project_root: Option<String>,
    repo: Option<String>,
}

fn parse_options(git_matches: &ArgMatches, matches: &ArgMatches) -> Options {
    let repo = matches
        .get_one::<String>("repo")
        .or_else(|| git_matches.get_one::<String>("repo"))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    Options {
        target_branch: matches
            .get_one::<String>("branch")
            .cloned()
            .unwrap_or_default(),
        fallback_branch: matches
            .get_one::<String>("fallback_branch")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        jobs: matches
            .get_one::<u64>("jobs")
            .copied()
            .unwrap_or(DEFAULT_JOBS),
        latest: matches.get_flag("latest"),
        no_latest: matches.get_flag("no_latest"),
        force_drop: matches.get_flag("force_drop"),
        safe_carry: matches.get_flag("safe_carry"),
        dry_run: matches.get_flag("dry_run"),
        verbose: matches.get_flag("verbose"),
        config_dir: matches.get_one::<String>("config_dir").cloned(),
        project_root: matches.get_one::<String>("project_root").cloned(),
        repo,
    }
}

pub(super) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    process::install_interrupt_handler();
    let options = parse_options(git_matches, matches);
    if options.target_branch.is_empty() {
        error("Missing checkout target branch");
        return ExitClass::Local;
    }
    let cwd = match std::env::current_dir().and_then(|path| path.canonicalize()) {
        Ok(path) => path,
        Err(_) => {
            error("the current folder cannot be read");
            return ExitClass::Local;
        }
    };
    let (settings, root, entries, root_alias) = match selection::load_workspace(
        options.config_dir.as_deref(),
        options.project_root.as_deref(),
        &cwd,
        super::WorkspaceChange::Change(options.repo.as_deref()),
    ) {
        Ok(loaded) => loaded,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let scope = match options.repo.clone() {
        Some(repo) => Some(repo),
        None => super::scope::infer_from_cwd(&root, &entries, &root_alias),
    };
    let Some(scope) = scope else {
        error("Missing checkout target context");
        say("Use: kontor git --repo <context|all> checkout <branch>");
        return ExitClass::Unexpected;
    };
    if options.latest && options.no_latest {
        error("Conflicting options: use either --latest or --no-latest");
        return ExitClass::Unexpected;
    }
    if options.force_drop && options.safe_carry {
        error("Conflicting options: use either --force-drop or --safe-carry");
        return ExitClass::Unexpected;
    }
    let Some(base_branch) = settings.base_branch.clone() else {
        error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    let latest_enabled =
        options.latest || (options.target_branch == base_branch && !options.no_latest);
    let fallback_branch = options
        .fallback_branch
        .clone()
        .unwrap_or_else(|| base_branch.clone());
    let selection = match selection::select_repos(&scope, &root, &entries, &settings, &root_alias) {
        Ok(selection) => selection,
        Err(problem) => {
            error(problem);
            return ExitClass::Unexpected;
        }
    };

    let repos = &selection.repos;
    let mut inspections: Vec<Option<Inspection>> = Vec::with_capacity(repos.len());
    let mut fatal_errors = Vec::new();
    for repo in repos {
        match inspect_repo(repo, options.verbose) {
            Ok(inspection) => inspections.push(Some(inspection)),
            Err(problem) => {
                fatal_errors.push(problem);
                inspections.push(None);
            }
        }
    }
    if process::interrupted() {
        return ExitClass::Code(130);
    }
    if !fatal_errors.is_empty() {
        for problem in fatal_errors {
            error(&problem);
        }
        return ExitClass::Unexpected;
    }

    let allow_skips = selection.kind == ScopeKind::All;
    let mut skipped = vec![false; repos.len()];
    let mut eligible = Vec::new();
    let mut dirty_skipped = Vec::new();
    let mut ahead_skipped = Vec::new();
    let mut operation_skipped = Vec::new();
    let mut detached_skipped = Vec::new();
    let mut dirty_blocked = Vec::new();
    let mut ahead_blocked = Vec::new();
    let mut ahead_blocked_needs_push = false;
    let mut operation_blocked = Vec::new();
    let mut detached_blocked = Vec::new();
    for (index, repo) in repos.iter().enumerate() {
        let Some(inspection) = inspections[index].as_ref() else {
            continue;
        };
        let operations = inspection.operation_labels();
        let dirty_blocks = inspection.dirty && !options.force_drop && !options.safe_carry;
        let ahead_blocks =
            (inspection.ahead > 0 || inspection.detached_unpushed.is_some()) && !options.force_drop;
        let operation_blocks = !operations.is_empty() && !options.force_drop;
        if !(dirty_blocks || ahead_blocks || operation_blocks) {
            eligible.push(index);
            continue;
        }
        let ahead_reason = ahead_blocks
            .then(|| unpushed_reason(&repo.label, inspection))
            .flatten();
        let operation_reason =
            operation_blocks.then(|| format!("{} ({operations} in progress)", repo.label));
        if allow_skips {
            skipped[index] = true;
            if dirty_blocks {
                dirty_skipped.push(repo.label.clone());
            }
            if let Some(reason) = ahead_reason {
                ahead_skipped.push(reason);
            }
            if let Some(oid) = &inspection.detached_unpushed
                && ahead_blocks
            {
                detached_skipped.push((repo.label.clone(), oid.clone()));
            }
            if let Some(reason) = operation_reason {
                operation_skipped.push(reason);
            }
        } else {
            if dirty_blocks {
                dirty_blocked.push(repo.label.clone());
            }
            if let Some(reason) = ahead_reason {
                ahead_blocked.push(reason);
            }
            if inspection.ahead > 0 && ahead_blocks {
                ahead_blocked_needs_push = true;
            }
            if let Some(oid) = &inspection.detached_unpushed
                && ahead_blocks
            {
                detached_blocked.push((repo.label.clone(), oid.clone()));
            }
            if let Some(reason) = operation_reason {
                operation_blocked.push(reason);
            }
        }
    }
    if !allow_skips
        && (!dirty_blocked.is_empty() || !ahead_blocked.is_empty() || !operation_blocked.is_empty())
    {
        error("Checkout blocked: finish current branch first");
        if !dirty_blocked.is_empty() {
            say(format!(
                "Uncommitted changes detected in: {}",
                dirty_blocked.join(", ")
            ));
            say("Commit or stash changes before checkout");
        }
        if !ahead_blocked.is_empty() {
            say(format!(
                "Unpushed commits detected in: {}",
                ahead_blocked.join(", ")
            ));
            for (label, oid) in &detached_blocked {
                say(detached_guidance(label, oid));
            }
            if ahead_blocked_needs_push {
                say("Push current branch in all listed repos before checkout");
            }
        }
        if !operation_blocked.is_empty() {
            say(format!(
                "Git operation in progress detected in: {}",
                operation_blocked.join(", ")
            ));
            say("Finish or abort the operation before checkout, or use --force-drop");
        }
        return ExitClass::Unexpected;
    }
    if allow_skips
        && (!dirty_skipped.is_empty() || !ahead_skipped.is_empty() || !operation_skipped.is_empty())
    {
        say("Checkout warning: skipping repos that require manual handling");
        if !dirty_skipped.is_empty() {
            say(format!(
                "Uncommitted changes detected in: {}",
                dirty_skipped.join(", ")
            ));
        }
        if !ahead_skipped.is_empty() {
            say(format!(
                "Unpushed commits detected in: {}",
                ahead_skipped.join(", ")
            ));
            for (label, oid) in &detached_skipped {
                say(detached_guidance(label, oid));
            }
        }
        if !operation_skipped.is_empty() {
            say(format!(
                "Git operation in progress detected in: {}",
                operation_skipped.join(", ")
            ));
        }
        if eligible.is_empty() {
            say("No clean repos remain to checkout; nothing changed");
        } else {
            say("Continuing checkout for clean repos only; handle skipped repos manually");
        }
    }
    if eligible.is_empty() {
        say("Checkout skipped: every targeted repo requires manual handling");
        return ExitClass::Success;
    }

    let mut branch_errors = Vec::new();
    let mut plans: Vec<Option<PlanItem>> = (0..repos.len()).map(|_| None).collect();
    for &index in &eligible {
        let repo = &repos[index];
        let Some(inspection) = inspections[index].as_ref() else {
            continue;
        };
        let target = branch_presence(&inspection.path, &options.target_branch, options.verbose);
        let fallback = branch_presence(&inspection.path, &fallback_branch, options.verbose);
        let (desired, local_exists) = if target.exists() {
            (options.target_branch.clone(), target.local)
        } else if fallback.exists() {
            (fallback_branch.clone(), fallback.local)
        } else {
            branch_errors.push(format!(
                "{}: neither '{}' nor fallback '{}' exists",
                repo.label, options.target_branch, fallback_branch
            ));
            continue;
        };
        let already_on_desired =
            current_branch(&inspection.path, options.verbose).as_deref() == Some(desired.as_str());
        if local_exists
            && !already_on_desired
            && let Some(owner) = other_worktree_owner(&inspection.path, &desired, options.verbose)
        {
            branch_errors.push(format!(
                "{}: branch '{desired}' is already checked out in another worktree ({owner})",
                repo.label
            ));
            continue;
        }
        let chosen_ref = if local_exists {
            format!("refs/heads/{desired}")
        } else {
            format!("refs/remotes/{REMOTE}/{desired}")
        };
        match local_path_collisions(
            &inspection.path,
            &chosen_ref,
            options.force_drop,
            options.verbose,
        ) {
            Ok(collisions) if !collisions.is_empty() => {
                let shown: Vec<&str> = collisions.iter().take(5).map(String::as_str).collect();
                let mut message = format!(
                    "{}: these files are not in Git here and would be overwritten by branch '{desired}': {}",
                    repo.label,
                    shown.join(", ")
                );
                if collisions.len() > shown.len() {
                    message.push_str(&format!(" (and {} more)", collisions.len() - shown.len()));
                }
                message.push_str("; move or commit them before checkout");
                branch_errors.push(message);
                continue;
            }
            Ok(_) => {}
            Err(problem) => {
                branch_errors.push(format!(
                    "{}: failed to check existing local files against '{desired}': {problem}",
                    repo.label
                ));
                continue;
            }
        }
        plans[index] = Some(PlanItem {
            repo_index: index,
            label: repo.label.clone(),
            path: inspection.path.clone(),
            desired,
            local_exists,
        });
    }
    if process::interrupted() {
        return ExitClass::Code(130);
    }
    if !branch_errors.is_empty() {
        for problem in branch_errors {
            error(&problem);
        }
        return ExitClass::Unexpected;
    }
    let ordered_plans: Vec<PlanItem> = eligible
        .iter()
        .filter_map(|index| plans[*index].clone())
        .collect();

    if options.dry_run {
        return preview(
            &options,
            &selection,
            &inspections,
            &ordered_plans,
            &fallback_branch,
            latest_enabled,
        );
    }

    let mut switched_flags = vec![false; repos.len()];
    let mut stashes: Vec<SavedStash> = Vec::new();

    if options.safe_carry {
        say("Safe-carry enabled: stashing scoped work, switching branch, then restoring changes");
        let mut dirty_indices: Vec<usize> = eligible
            .iter()
            .copied()
            .filter(|index| {
                inspections[*index]
                    .as_ref()
                    .is_some_and(|inspection| inspection.dirty)
            })
            .collect();
        dirty_indices.sort_by(|left, right| {
            let left_path = &repos[*left].path;
            let right_path = &repos[*right].path;
            right_path
                .components()
                .count()
                .cmp(&left_path.components().count())
                .then_with(|| left_path.cmp(right_path))
        });
        let submodule_only: Vec<usize> = dirty_indices
            .iter()
            .copied()
            .filter(|index| {
                inspections[*index]
                    .as_ref()
                    .is_some_and(|inspection| !inspection.carryable_dirty)
            })
            .collect();
        for index in &submodule_only {
            say(format!(
                "{}: changes only inside submodules; they stay in place",
                repos[*index].label
            ));
        }
        dirty_indices.retain(|index| {
            inspections[*index]
                .as_ref()
                .is_some_and(|inspection| inspection.carryable_dirty)
        });
        let mut stash_failure: Option<i32> = None;
        if dirty_indices.is_empty() {
            say("Safe-carry: no local changes to stash");
        } else {
            for index in dirty_indices {
                if process::interrupted() {
                    stash_failure = Some(130);
                    break;
                }
                let repo = &repos[index];
                let outcome = stash::stash_repo(&repo.path, &repo.label, options.verbose);
                if let Some(saved) = outcome.saved {
                    stashes.push(saved);
                }
                if let Some(problem) = outcome.failure {
                    error(&problem);
                    stash_failure = Some(nonzero(outcome.code));
                    break;
                }
                if process::interrupted() {
                    stash_failure = Some(130);
                    break;
                }
            }
            if stash_failure.is_none() && process::interrupted() {
                stash_failure = Some(130);
            }
            if stash_failure.is_none() {
                say(format!("Safe-carry: stashed {} repo(s)", stashes.len()));
            }
        }
        if let Some(mut code) = stash_failure {
            if code == 130 {
                error("Checkout interrupted");
            }
            if !stashes.is_empty() {
                say("Checkout failed; restoring stashed changes from safe-carry");
                let report = stash::restore_stashes(&stashes, options.verbose);
                if let Some((_, restore_code)) = report.failures.first() {
                    code = *restore_code;
                }
            }
            report_switched_status(repos, &switched_flags, &skipped);
            return ExitClass::Code(clamp_code(code));
        }
    }

    if options.force_drop {
        say("Force-drop enabled: local checkout blockers will be discarded in scoped repos only");
        for &index in &eligible {
            if process::interrupted() {
                report_switched_status(repos, &switched_flags, &skipped);
                return ExitClass::Code(130);
            }
            let repo = &repos[index];
            let Some(inspection) = inspections[index].as_ref() else {
                continue;
            };
            if !inspection.has_blockers() {
                continue;
            }
            if let Err((code, problem)) =
                force_drop_repo(inspection, &repo.label, &repo.path, options.verbose)
            {
                error(&problem);
                report_switched_status(repos, &switched_flags, &skipped);
                return ExitClass::Code(clamp_code(code));
            }
        }
        if process::interrupted() {
            report_switched_status(repos, &switched_flags, &skipped);
            return ExitClass::Code(130);
        }
    }

    let worker_count = usize::try_from(options.jobs)
        .unwrap_or(MAX_WRITERS)
        .clamp(1, MAX_WRITERS)
        .min(ordered_plans.len().max(1));
    for plan in &ordered_plans {
        print_checkout_target(
            &plan.label,
            &plan.desired,
            &selection.primary_label,
            &options.target_branch,
            &fallback_branch,
        );
    }
    if ordered_plans.len() > 1 {
        say(format!(
            "Checkout plan: repos={} latest={} jobs={}",
            ordered_plans.len(),
            if latest_enabled { "yes" } else { "no" },
            worker_count
        ));
    }

    let results = execute_plans(
        &ordered_plans,
        latest_enabled,
        &stashes,
        options.verbose,
        worker_count,
    );
    for result in &results {
        switched_flags[result.repo_index] = result.switched;
    }
    let any_failure = results.iter().any(|result| result.failure.is_some());
    let single = ordered_plans.len() == 1;
    let mut failure_code: Option<i32> = None;
    for result in &results {
        if result.skipped_latest {
            say(format!(
                "{}: {REMOTE}/{} not found; skipping latest sync",
                result.label, result.desired
            ));
        }
        if let Some(failure) = &result.failure {
            if single {
                error(&failure.message);
            } else {
                say(&failure.message);
            }
            if failure_code.is_none() {
                failure_code = Some(if single && !process::interrupted() {
                    failure.code
                } else if failure.interrupted {
                    130
                } else {
                    1
                });
            }
        }
    }
    if any_failure && !single && !process::interrupted() {
        failure_code = Some(1);
    }
    if process::interrupted() {
        failure_code = Some(130);
    }
    let had_failure = failure_code.is_some();
    if options.safe_carry && !stashes.is_empty() {
        if had_failure {
            say("Checkout failed; restoring stashed changes from safe-carry");
        }
        let report = stash::restore_stashes(&stashes, options.verbose);
        if let Some((_, restore_code)) = report.failures.first() {
            failure_code = Some(nonzero(*restore_code));
        }
        if process::interrupted() {
            if !had_failure {
                failure_code = Some(130);
                if report.failures.is_empty() {
                    error("Interrupted during safe-carry restore; changes were restored");
                }
            } else if failure_code.is_none() {
                failure_code = Some(130);
            }
        }
    }
    if failure_code.is_none() {
        let latest_completed =
            latest_enabled && !results.iter().any(|result| result.skipped_latest);
        say(completion_line(ordered_plans.len(), latest_completed));
    }
    if let Some(code) = failure_code {
        report_switched_status(repos, &switched_flags, &skipped);
        return ExitClass::Code(clamp_code(code));
    }
    ExitClass::Success
}

fn preview(
    options: &Options,
    selection: &selection::Selection,
    inspections: &[Option<Inspection>],
    plans: &[PlanItem],
    fallback_branch: &str,
    latest_enabled: bool,
) -> ExitClass {
    if options.safe_carry {
        say("Safe-carry enabled: stashing scoped work, switching branch, then restoring changes");
        let mut dirty = 0usize;
        for plan in plans {
            let Some(inspection) = inspections[plan.repo_index].as_ref() else {
                continue;
            };
            if inspection.dirty && inspection.carryable_dirty {
                dirty += 1;
                say(format!("{}: safe-carry stash", plan.label));
            } else if inspection.dirty {
                say(format!(
                    "{}: changes only inside submodules; they stay in place",
                    plan.label
                ));
            }
        }
        if dirty == 0 {
            say("Safe-carry: no local changes to stash");
        } else {
            say(format!("Safe-carry dry-run: would stash {dirty} repo(s)"));
        }
    }
    if options.force_drop {
        say("Force-drop enabled: local checkout blockers will be discarded in scoped repos only");
        for plan in plans {
            let Some(inspection) = inspections[plan.repo_index].as_ref() else {
                continue;
            };
            if !inspection.has_blockers() {
                continue;
            }
            for line in force_drop_commit_lines(inspection, &plan.label) {
                say(&line);
            }
            for action in force_drop_actions(inspection) {
                let args: Vec<&str> = action.iter().map(String::as_str).collect();
                say(display_command(&plan.path, &args));
            }
        }
    }
    for plan in plans {
        print_checkout_target(
            &plan.label,
            &plan.desired,
            &selection.primary_label,
            &options.target_branch,
            fallback_branch,
        );
        let switch = switch_args(plan.local_exists, &plan.desired);
        let refs: Vec<&str> = switch.iter().map(String::as_str).collect();
        say(display_command(&plan.path, &refs));
        if latest_enabled {
            let fetch = ["fetch".to_owned(), "--prune".to_owned(), REMOTE.to_owned()];
            let refs: Vec<&str> = fetch.iter().map(String::as_str).collect();
            say(display_command(&plan.path, &refs));
        }
    }
    let latest_skipped = latest_enabled
        && plans
            .iter()
            .any(|plan| !branch_exists_on_origin(&plan.path, &plan.desired, options.verbose));
    say(completion_line(
        plans.len(),
        latest_enabled && !latest_skipped,
    ));
    if options.safe_carry {
        let dirty = plans
            .iter()
            .filter(|plan| {
                inspections[plan.repo_index]
                    .as_ref()
                    .is_some_and(|inspection| inspection.dirty && inspection.carryable_dirty)
            })
            .count();
        if dirty > 0 {
            say(format!(
                "Safe-carry dry-run: would restore {dirty} repo(s) after checkout"
            ));
        }
    }
    ExitClass::Success
}

#[derive(Debug, Clone)]
struct PlanItem {
    repo_index: usize,
    label: String,
    path: PathBuf,
    desired: String,
    local_exists: bool,
}

struct Inspection {
    path: PathBuf,
    dirty: bool,
    carryable_dirty: bool,
    ahead: usize,
    upstream: bool,
    head_oid: Option<String>,
    detached_unpushed: Option<String>,
    merge_oid: Option<String>,
    rebase_oid: Option<String>,
    cherry_oid: Option<String>,
    revert_oid: Option<String>,
}

impl Inspection {
    fn has_blockers(&self) -> bool {
        self.dirty
            || self.ahead > 0
            || self.detached_unpushed.is_some()
            || self.merge_oid.is_some()
            || self.rebase_oid.is_some()
            || self.cherry_oid.is_some()
            || self.revert_oid.is_some()
    }

    fn operation_labels(&self) -> String {
        let mut labels = Vec::new();
        if self.merge_oid.is_some() {
            labels.push("merge");
        }
        if self.rebase_oid.is_some() {
            labels.push("rebase");
        }
        if self.cherry_oid.is_some() {
            labels.push("cherry-pick");
        }
        if self.revert_oid.is_some() {
            labels.push("revert");
        }
        labels.join(", ")
    }
}

fn unpushed_reason(label: &str, inspection: &Inspection) -> Option<String> {
    let mut parts = Vec::new();
    if inspection.ahead > 0 {
        parts.push(format!("+{} ahead", inspection.ahead));
    }
    if let Some(oid) = &inspection.detached_unpushed {
        parts.push(format!("detached commit {oid}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{label} ({})", parts.join(", ")))
    }
}

fn detached_guidance(label: &str, oid: &str) -> String {
    format!(
        "Detached HEAD commit {oid} in {label} is not on any branch or tag; save it with: git branch <name> {oid}"
    )
}

fn inspect_repo(repo: &ChosenRepo, verbose: bool) -> Result<Inspection, String> {
    let path = &repo.path;
    if !path.is_dir() {
        return Err(format!(
            "{}: repository path is missing: {}",
            repo.label,
            path.display()
        ));
    }
    let top = process::read_git(path, &["rev-parse", "--show-toplevel"], verbose);
    if !top.success() {
        let detail = top.detail();
        return Err(format!(
            "{}: not a Git repository{}",
            repo.label,
            detail_suffix(&detail)
        ));
    }
    let actual = Path::new(top.stdout.trim())
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(top.stdout.trim()));
    let expected = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if actual != expected {
        return Err(format!("{}: path is not a Git checkout root", repo.label));
    }
    let lock_query = process::read_git(path, &["rev-parse", "--git-path", "index.lock"], verbose);
    if lock_query.success() {
        let lock = lock_query.stdout.trim();
        if !lock.is_empty() {
            let lock_path = Path::new(lock);
            let lock_path = if lock_path.is_absolute() {
                lock_path.to_path_buf()
            } else {
                path.join(lock_path)
            };
            if std::fs::symlink_metadata(&lock_path).is_ok() {
                return Err(format!(
                    "{}: index.lock exists: {}",
                    repo.label,
                    lock_path.display()
                ));
            }
        }
    }
    let status = process::read_git(path, &["status", "--porcelain=v1"], verbose);
    if !status.success() {
        return Err(format!(
            "{}: git status failed{}",
            repo.label,
            detail_suffix(&status.detail())
        ));
    }
    let dirty = !status.stdout.trim().is_empty();
    let carryable_dirty = if dirty {
        let carryable = process::read_git(
            path,
            &["status", "--porcelain=v1", "--ignore-submodules=dirty"],
            verbose,
        );
        if !carryable.success() {
            let detail = carryable.detail();
            return Err(format!(
                "{}: git status failed{}",
                repo.label,
                detail_suffix(&detail)
            ));
        }
        !carryable.stdout.trim().is_empty()
    } else {
        false
    };
    let head = process::read_git(path, &["rev-parse", "--verify", "HEAD"], verbose);
    let head_oid = head
        .success()
        .then(|| head.stdout.trim().to_owned())
        .filter(|value| !value.is_empty());
    let upstream_ref = process::read_git(
        path,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
        verbose,
    );
    let upstream = upstream_ref.success();
    let ahead = if upstream {
        let counts = process::read_git(
            path,
            &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
            verbose,
        );
        if !counts.success() {
            let detail = counts.detail();
            return Err(format!(
                "{}: git rev-list failed{}",
                repo.label,
                detail_suffix(&detail)
            ));
        }
        let Some(value) = counts.stdout.split_whitespace().nth(1) else {
            return Err(format!(
                "{}: git rev-list returned unexpected output: {}",
                repo.label,
                counts.stdout.trim()
            ));
        };
        value.parse::<usize>().map_err(|_| {
            format!(
                "{}: git rev-list returned an invalid count: {value}",
                repo.label
            )
        })?
    } else {
        0
    };
    let symbol = process::read_git(
        path,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        verbose,
    );
    let detached_unpushed = if !symbol.success() {
        match &head_oid {
            Some(oid) => {
                let contains = process::read_git(
                    path,
                    &[
                        "for-each-ref",
                        "--contains",
                        "HEAD",
                        "--format=%(refname)",
                        "refs/heads",
                        "refs/remotes",
                        "refs/tags",
                    ],
                    verbose,
                );
                if !contains.success() {
                    let detail = contains.detail();
                    return Err(format!(
                        "{}: git for-each-ref failed{}",
                        repo.label,
                        detail_suffix(&detail)
                    ));
                }
                if contains.stdout.trim().is_empty() {
                    Some(oid.clone())
                } else {
                    None
                }
            }
            None => None,
        }
    } else {
        None
    };
    let merge_oid = optional_ref(path, "MERGE_HEAD", verbose);
    let rebase_head = optional_ref(path, "REBASE_HEAD", verbose);
    let rebase_folder = git_path_is_dir(path, "rebase-merge", verbose)
        || git_path_is_dir(path, "rebase-apply", verbose);
    let rebase_oid = if rebase_folder {
        Some(rebase_head.unwrap_or_default())
    } else {
        None
    };
    let cherry_oid = optional_ref(path, "CHERRY_PICK_HEAD", verbose);
    let revert_oid = optional_ref(path, "REVERT_HEAD", verbose);
    Ok(Inspection {
        path: path.clone(),
        dirty,
        carryable_dirty,
        ahead,
        upstream,
        head_oid,
        detached_unpushed,
        merge_oid,
        rebase_oid,
        cherry_oid,
        revert_oid,
    })
}

fn git_path_is_dir(path: &Path, name: &str, verbose: bool) -> bool {
    let query = process::read_git(path, &["rev-parse", "--git-path", name], verbose);
    if !query.success() {
        return false;
    }
    let value = query.stdout.trim();
    if value.is_empty() {
        return false;
    }
    let candidate = Path::new(value);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        path.join(candidate)
    };
    resolved.is_dir()
}

fn optional_ref(path: &Path, name: &str, verbose: bool) -> Option<String> {
    let result = process::read_git(path, &["rev-parse", "--verify", "--quiet", name], verbose);
    result.success().then(|| result.stdout.trim().to_owned())
}

#[derive(Debug, Clone, Copy)]
struct BranchPresence {
    local: bool,
    remote: bool,
}

impl BranchPresence {
    fn exists(self) -> bool {
        self.local || self.remote
    }
}

fn branch_presence(path: &Path, branch: &str, verbose: bool) -> BranchPresence {
    let local_ref = format!("refs/heads/{branch}");
    let remote_ref = format!("refs/remotes/{REMOTE}/{branch}");
    let local = process::read_git(
        path,
        &["show-ref", "--verify", "--quiet", local_ref.as_str()],
        verbose,
    )
    .success();
    let remote = !local
        && process::read_git(
            path,
            &["show-ref", "--verify", "--quiet", remote_ref.as_str()],
            verbose,
        )
        .success();
    BranchPresence { local, remote }
}

fn branch_exists_on_origin(path: &Path, branch: &str, verbose: bool) -> bool {
    let remote_ref = format!("refs/remotes/{REMOTE}/{branch}");
    process::read_git(
        path,
        &["show-ref", "--verify", "--quiet", remote_ref.as_str()],
        verbose,
    )
    .success()
}

struct WorktreeListEntry {
    path: String,
    branch: Option<String>,
}

fn parse_worktree_list(output: &str) -> Vec<WorktreeListEntry> {
    let mut entries = Vec::new();
    let mut path: Option<String> = None;
    let mut branch: Option<String> = None;
    for line in output.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if let Some(path) = path.take() {
                entries.push(WorktreeListEntry {
                    path,
                    branch: branch.take(),
                });
            } else {
                branch = None;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            path = Some(rest.to_owned());
        } else if let Some(rest) = line.strip_prefix("branch ") {
            branch = Some(rest.trim().to_owned());
        }
    }
    entries
}

fn main_worktree_owner(path: &Path, listed: &str, verbose: bool) -> String {
    let configured = process::read_git(path, &["config", "--get", "core.worktree"], verbose);
    if configured.success() {
        let value = configured.stdout.trim();
        if !value.is_empty() {
            let relative = Path::new(value);
            let resolved = if relative.is_absolute() {
                relative.to_path_buf()
            } else {
                Path::new(listed).join(relative)
            };
            let resolved = resolved.canonicalize().unwrap_or(resolved);
            return resolved.to_string_lossy().into_owned();
        }
    }
    listed.to_owned()
}

fn other_worktree_owner(path: &Path, branch: &str, verbose: bool) -> Option<String> {
    let result = process::read_git(path, &["worktree", "list", "--porcelain"], verbose);
    if !result.success() {
        return None;
    }
    let wanted = format!("refs/heads/{branch}");
    for (position, entry) in parse_worktree_list(&result.stdout).into_iter().enumerate() {
        if entry.branch.as_deref() != Some(wanted.as_str()) {
            continue;
        }
        let owner = if position == 0 {
            main_worktree_owner(path, &entry.path, verbose)
        } else {
            entry.path
        };
        let owner_path = Path::new(&owner);
        let canonical = owner_path
            .canonicalize()
            .unwrap_or_else(|_| owner_path.to_path_buf());
        return Some(canonical.to_string_lossy().into_owned());
    }
    None
}

fn local_path_collisions(
    path: &Path,
    chosen_ref: &str,
    force_drop: bool,
    verbose: bool,
) -> Result<Vec<String>, String> {
    let tracked = process::read_git(
        path,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            "--full-tree",
            chosen_ref,
        ],
        verbose,
    );
    if !tracked.success() {
        let detail = tracked.detail();
        return Err(format!("git ls-tree failed{}", detail_suffix(&detail)));
    }
    let indexed = process::read_git(path, &["ls-files", "-s", "-z"], verbose);
    if !indexed.success() {
        let detail = indexed.detail();
        return Err(format!("git ls-files failed{}", detail_suffix(&detail)));
    }
    let mut index_paths = HashSet::new();
    let mut index_lower_paths = HashSet::new();
    let mut index_file_or_link = HashSet::new();
    for entry in indexed.stdout.split('\0').filter(|value| !value.is_empty()) {
        let Some((metadata, indexed_path)) = entry.split_once('\t') else {
            continue;
        };
        index_paths.insert(indexed_path.to_owned());
        index_lower_paths.insert(indexed_path.to_lowercase());
        let mode = metadata.split(' ').next().unwrap_or("");
        if matches!(mode, "100644" | "100755" | "120000") {
            index_file_or_link.insert(indexed_path.to_owned());
        }
    }
    let mut collisions = Vec::new();
    for tracked_path in tracked.stdout.split('\0').filter(|value| !value.is_empty()) {
        if index_paths.contains(tracked_path) {
            continue;
        }
        if folder_parts(tracked_path)
            .iter()
            .any(|part| index_file_or_link.contains(*part))
        {
            continue;
        }
        if index_lower_paths.contains(&tracked_path.to_lowercase()) {
            continue;
        }
        let probe = probe_local_path(path, tracked_path);
        match probe.kind {
            LocalPathKind::Folder => {
                let others = process::read_git(
                    path,
                    &[
                        "--literal-pathspecs",
                        "ls-files",
                        "--others",
                        "-z",
                        "--",
                        tracked_path,
                    ],
                    verbose,
                );
                if !others.success() {
                    let detail = others.detail();
                    return Err(format!("git ls-files failed{}", detail_suffix(&detail)));
                }
                for other in others.stdout.split('\0').filter(|value| !value.is_empty()) {
                    collisions.push(other.to_owned());
                }
            }
            LocalPathKind::Other => collisions.push(tracked_path.to_owned()),
            LocalPathKind::Missing => {
                if let Some(blocker) = probe.blocker {
                    collisions.push(blocker);
                }
            }
        }
    }
    collisions.sort();
    collisions.dedup();
    if force_drop && !collisions.is_empty() {
        collisions = ignored_collisions(path, collisions, verbose)?;
    }
    Ok(collisions)
}

fn folder_parts(path: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut end = 0;
    while let Some(index) = path[end..].find('/') {
        let slash = end + index;
        if slash > 0 {
            parts.push(&path[..slash]);
        }
        end = slash + 1;
    }
    parts
}

enum LocalPathKind {
    Missing,
    Folder,
    Other,
}

struct LocalPathProbe {
    kind: LocalPathKind,
    blocker: Option<String>,
}

fn probe_local_path(root: &Path, relative: &str) -> LocalPathProbe {
    let (parents, last) = relative.rsplit_once('/').unwrap_or(("", relative));
    let mut current = PathBuf::new();
    let mut label = String::new();
    if !parents.is_empty() {
        for part in parents.split('/') {
            if !label.is_empty() {
                label.push('/');
            }
            label.push_str(part);
            current.push(part);
            match std::fs::symlink_metadata(root.join(&current)) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Ok(_) => {
                    return LocalPathProbe {
                        kind: LocalPathKind::Missing,
                        blocker: Some(label),
                    };
                }
                Err(_) => {
                    return LocalPathProbe {
                        kind: LocalPathKind::Missing,
                        blocker: None,
                    };
                }
            }
        }
    }
    if !label.is_empty() {
        label.push('/');
    }
    label.push_str(last);
    current.push(last);
    match std::fs::symlink_metadata(root.join(&current)) {
        Ok(metadata) if metadata.file_type().is_dir() => LocalPathProbe {
            kind: LocalPathKind::Folder,
            blocker: None,
        },
        Ok(_) => LocalPathProbe {
            kind: LocalPathKind::Other,
            blocker: None,
        },
        Err(_) => LocalPathProbe {
            kind: LocalPathKind::Missing,
            blocker: None,
        },
    }
}

fn ignored_collisions(
    path: &Path,
    collisions: Vec<String>,
    verbose: bool,
) -> Result<Vec<String>, String> {
    let mut input = Vec::new();
    for collision in &collisions {
        input.extend_from_slice(b"./");
        input.extend_from_slice(collision.as_bytes());
        input.push(0);
    }
    let result =
        process::read_git_with_input(path, &["check-ignore", "-z", "--stdin"], &input, verbose);
    if result.interrupted || (result.code != 0 && result.code != 1) {
        let detail = result.detail();
        return Err(format!(
            "git check-ignore failed (exit {}){}",
            result.code,
            detail_suffix(&detail)
        ));
    }
    if result.code == 1 {
        return Ok(Vec::new());
    }
    let ignored: HashSet<&str> = result
        .stdout
        .split('\0')
        .filter_map(|value| {
            let value = value.strip_prefix("./").unwrap_or(value);
            (!value.is_empty()).then_some(value)
        })
        .collect();
    Ok(collisions
        .into_iter()
        .filter(|collision| ignored.contains(collision.as_str()))
        .collect())
}

fn switch_args(local_exists: bool, branch: &str) -> Vec<String> {
    if local_exists {
        vec![
            "switch".to_owned(),
            "--no-recurse-submodules".to_owned(),
            "--no-overwrite-ignore".to_owned(),
            "--".to_owned(),
            branch.to_owned(),
        ]
    } else {
        vec![
            "switch".to_owned(),
            "--no-recurse-submodules".to_owned(),
            "--no-overwrite-ignore".to_owned(),
            "--track".to_owned(),
            "-c".to_owned(),
            branch.to_owned(),
            format!("{REMOTE}/{branch}"),
        ]
    }
}

fn saved_untracked_collisions(
    path: &Path,
    oid: &str,
    branch: &str,
    verbose: bool,
) -> Result<Vec<String>, String> {
    let third_parent = format!("{oid}^3");
    let exists = process::read_git(
        path,
        &["rev-parse", "--verify", "--quiet", third_parent.as_str()],
        verbose,
    );
    if !exists.success() {
        if exists.code == 1 && !exists.interrupted {
            return Ok(Vec::new());
        }
        let detail = exists.detail();
        return Err(format!(
            "git rev-parse failed (exit {}){}",
            exists.code,
            detail_suffix(&detail)
        ));
    }
    let untracked = tree_tracked_paths(path, third_parent.as_str(), verbose)?;
    let origin_ref = format!("refs/remotes/{REMOTE}/{branch}");
    let origin_paths = tree_tracked_paths(path, origin_ref.as_str(), verbose)?;
    let head_paths: HashSet<String> = tree_tracked_paths(path, "HEAD", verbose)?
        .into_iter()
        .collect();
    let mut added: Vec<&str> = origin_paths
        .iter()
        .filter(|tracked| !head_paths.contains(*tracked))
        .map(String::as_str)
        .collect();
    added.sort();
    let mut collisions: Vec<String> = untracked
        .into_iter()
        .filter(|candidate| {
            added
                .iter()
                .any(|added_path| paths_collide_ignoring_case(candidate, added_path))
        })
        .collect();
    collisions.sort();
    collisions.dedup();
    Ok(collisions)
}

fn tree_tracked_paths(path: &Path, reference: &str, verbose: bool) -> Result<Vec<String>, String> {
    let result = process::read_git(
        path,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            "--full-tree",
            reference,
        ],
        verbose,
    );
    if !result.success() {
        let detail = result.detail();
        return Err(format!("git ls-tree failed{}", detail_suffix(&detail)));
    }
    Ok(result
        .stdout
        .split('\0')
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect())
}

fn paths_collide_ignoring_case(left: &str, right: &str) -> bool {
    let left = left.to_lowercase();
    let right = right.to_lowercase();
    left == right || path_inside(&left, &right) || path_inside(&right, &left)
}

fn path_inside(path: &str, folder: &str) -> bool {
    path.len() > folder.len()
        && path.starts_with(folder)
        && path.as_bytes().get(folder.len()) == Some(&b'/')
}

fn not_updated_collision_message(label: &str, branch: &str, collisions: &[String]) -> String {
    let shown: Vec<&str> = collisions.iter().take(5).map(String::as_str).collect();
    let mut message = format!(
        "{label}: not updated: these files are not in Git here and would be overwritten by {REMOTE}/{branch}: {}",
        shown.join(", ")
    );
    if collisions.len() > shown.len() {
        message.push_str(&format!(" (and {} more)", collisions.len() - shown.len()));
    }
    message.push_str("; move or commit them and run the command again");
    message
}

fn fast_forward_args(branch: &str) -> Vec<String> {
    vec![
        "merge".to_owned(),
        "--ff-only".to_owned(),
        "--no-overwrite-ignore".to_owned(),
        format!("refs/remotes/{REMOTE}/{branch}"),
    ]
}

struct RepoResult {
    repo_index: usize,
    label: String,
    desired: String,
    switched: bool,
    synced: bool,
    skipped_latest: bool,
    failure: Option<Failure>,
}

struct Failure {
    message: String,
    code: i32,
    interrupted: bool,
}

fn execute_plans(
    plans: &[PlanItem],
    latest_enabled: bool,
    stashes: &[SavedStash],
    verbose: bool,
    workers: usize,
) -> Vec<RepoResult> {
    if plans.len() == 1 {
        return vec![run_checkout_one(
            &plans[0],
            latest_enabled,
            stashes,
            verbose,
        )];
    }
    let next = AtomicUsize::new(0);
    let (sender, receiver) = std::sync::mpsc::channel::<RepoResult>();
    std::thread::scope(|scope| {
        for _ in 0..workers.min(plans.len()).max(1) {
            let sender = sender.clone();
            let next = &next;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= plans.len() {
                        break;
                    }
                    let result = if process::interrupted() {
                        interrupted_result(&plans[index])
                    } else {
                        run_checkout_one(&plans[index], latest_enabled, stashes, verbose)
                    };
                    if sender.send(result).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
    });
    let mut slots: Vec<Option<RepoResult>> = (0..plans.len()).map(|_| None).collect();
    for result in receiver {
        let plan_index = plans
            .iter()
            .position(|plan| plan.repo_index == result.repo_index)
            .unwrap_or(0);
        slots[plan_index] = Some(result);
    }
    let mut results = Vec::new();
    for (index, slot) in slots.into_iter().enumerate() {
        results.push(slot.unwrap_or_else(|| interrupted_result(&plans[index])));
    }
    results
}

fn interrupted_result(plan: &PlanItem) -> RepoResult {
    RepoResult {
        repo_index: plan.repo_index,
        label: plan.label.clone(),
        desired: plan.desired.clone(),
        switched: false,
        synced: false,
        skipped_latest: false,
        failure: Some(Failure {
            message: format!("{}: interrupted", plan.label),
            code: 130,
            interrupted: true,
        }),
    }
}

fn current_branch(path: &Path, verbose: bool) -> Option<String> {
    let result = process::cleanup_read_git(path, &["symbolic-ref", "--quiet", "HEAD"], verbose);
    if !result.success() {
        return None;
    }
    let value = result.stdout.trim();
    let name = value.strip_prefix("refs/heads/")?;
    (!name.is_empty()).then(|| name.to_owned())
}

fn interrupted_failure(label: &str) -> Failure {
    Failure {
        message: format!("{label}: interrupted"),
        code: 130,
        interrupted: true,
    }
}

fn run_checkout_one(
    plan: &PlanItem,
    latest_enabled: bool,
    stashes: &[SavedStash],
    verbose: bool,
) -> RepoResult {
    let mut result = RepoResult {
        repo_index: plan.repo_index,
        label: plan.label.clone(),
        desired: plan.desired.clone(),
        switched: false,
        synced: false,
        skipped_latest: false,
        failure: None,
    };
    if process::interrupted() {
        result.failure = Some(interrupted_failure(&plan.label));
        return result;
    }
    let switch = switch_args(plan.local_exists, &plan.desired);
    let switch_refs: Vec<&str> = switch.iter().map(String::as_str).collect();
    let switched = process::write_git(&plan.path, &switch_refs, verbose);
    if !switched.success() {
        if current_branch(&plan.path, verbose).as_deref() == Some(plan.desired.as_str()) {
            result.switched = true;
            if process::interrupted() {
                result.failure = Some(interrupted_failure(&plan.label));
            } else {
                let detail = switched.detail();
                result.failure = Some(Failure {
                    message: format!(
                        "{}: switched to '{}' but a hook failed{}",
                        plan.label,
                        plan.desired,
                        detail_suffix(&detail)
                    ),
                    code: nonzero(switched.code),
                    interrupted: false,
                });
            }
        } else if switched.interrupted || process::interrupted() {
            result.failure = Some(interrupted_failure(&plan.label));
        } else {
            let detail = switched.detail();
            result.failure = Some(Failure {
                message: format!(
                    "{}: failed to switch branch{}",
                    plan.label,
                    detail_suffix(&detail)
                ),
                code: nonzero(switched.code),
                interrupted: false,
            });
        }
        return result;
    }
    result.switched = true;
    if process::interrupted() {
        result.failure = Some(interrupted_failure(&plan.label));
        return result;
    }
    if !latest_enabled {
        return result;
    }
    let fetch = ["fetch", "--prune", REMOTE];
    let fetched = process::network_git(&plan.path, &fetch, verbose);
    if !fetched.success() {
        if fetched.interrupted || process::interrupted() {
            result.failure = Some(interrupted_failure(&plan.label));
        } else {
            let detail = fetched.detail();
            result.failure = Some(Failure {
                message: format!(
                    "{}: failed to fetch {REMOTE}{}",
                    plan.label,
                    detail_suffix(&detail)
                ),
                code: nonzero(fetched.code),
                interrupted: false,
            });
        }
        return result;
    }
    if process::interrupted() {
        result.failure = Some(interrupted_failure(&plan.label));
        return result;
    }
    if !branch_exists_on_origin(&plan.path, &plan.desired, verbose) {
        if process::interrupted() {
            result.failure = Some(interrupted_failure(&plan.label));
        } else {
            result.skipped_latest = true;
        }
        return result;
    }
    if process::interrupted() {
        result.failure = Some(interrupted_failure(&plan.label));
        return result;
    }
    if let Some(stash) = stashes.iter().find(|stash| stash.path == plan.path)
        && let Some(oid) = stash.oid.as_deref()
    {
        match saved_untracked_collisions(&plan.path, oid, &plan.desired, verbose) {
            Ok(collisions) if !collisions.is_empty() => {
                result.failure = Some(Failure {
                    message: not_updated_collision_message(&plan.label, &plan.desired, &collisions),
                    code: 1,
                    interrupted: false,
                });
                return result;
            }
            Ok(_) => {}
            Err(problem) => {
                if process::interrupted() {
                    result.failure = Some(interrupted_failure(&plan.label));
                } else {
                    result.failure = Some(Failure {
                        message: format!(
                            "{}: failed to check stashed untracked files against {REMOTE}/{}{}",
                            plan.label,
                            plan.desired,
                            detail_suffix(&problem)
                        ),
                        code: 1,
                        interrupted: false,
                    });
                }
                return result;
            }
        }
    }
    let pull = fast_forward_args(&plan.desired);
    let pull_refs: Vec<&str> = pull.iter().map(String::as_str).collect();
    let pulled = process::write_git(&plan.path, &pull_refs, verbose);
    if !pulled.success() {
        if pulled.interrupted || process::interrupted() {
            result.failure = Some(interrupted_failure(&plan.label));
        } else {
            let detail = pulled.detail();
            result.failure = Some(Failure {
                message: format!(
                    "{}: failed to fast-forward to {REMOTE}/{}{}",
                    plan.label,
                    plan.desired,
                    detail_suffix(&detail)
                ),
                code: nonzero(pulled.code),
                interrupted: false,
            });
        }
        return result;
    }
    if process::interrupted() {
        result.failure = Some(interrupted_failure(&plan.label));
        return result;
    }
    result.synced = true;
    result
}

fn force_drop_actions(inspection: &Inspection) -> Vec<Vec<String>> {
    let mut actions = Vec::new();
    if inspection.merge_oid.is_some() {
        actions.push(vec!["merge".to_owned(), "--abort".to_owned()]);
    }
    if inspection.rebase_oid.is_some() {
        actions.push(vec!["rebase".to_owned(), "--abort".to_owned()]);
    }
    if inspection.cherry_oid.is_some() {
        actions.push(vec!["cherry-pick".to_owned(), "--abort".to_owned()]);
    }
    if inspection.revert_oid.is_some() {
        actions.push(vec!["revert".to_owned(), "--abort".to_owned()]);
    }
    if inspection.dirty {
        actions.push(vec![
            "reset".to_owned(),
            "--hard".to_owned(),
            "HEAD".to_owned(),
        ]);
        actions.push(vec!["clean".to_owned(), "-fd".to_owned()]);
    }
    if inspection.ahead > 0 && inspection.upstream {
        actions.push(vec![
            "reset".to_owned(),
            "--hard".to_owned(),
            "@{upstream}".to_owned(),
        ]);
    }
    actions
}

fn force_drop_commit_lines(inspection: &Inspection, label: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if inspection.ahead > 0
        && inspection.upstream
        && let Some(drops) = &inspection.head_oid
    {
        lines.push(format!("{label}: will drop commit {drops}"));
    }
    if let Some(drops) = &inspection.detached_unpushed {
        lines.push(format!("{label}: will drop detached commit {drops}"));
    }
    if inspection.dirty
        && let Some(head) = &inspection.head_oid
    {
        lines.push(format!(
            "{label}: will drop uncommitted changes on commit {head}"
        ));
    }
    for (name, oid) in [
        ("merge", &inspection.merge_oid),
        ("rebase", &inspection.rebase_oid),
        ("cherry-pick", &inspection.cherry_oid),
        ("revert", &inspection.revert_oid),
    ] {
        if let Some(oid) = oid {
            if oid.is_empty() {
                lines.push(format!("{label}: will drop {name} operation in progress"));
            } else {
                lines.push(format!("{label}: will drop {name} commit {oid}"));
            }
        }
    }
    lines
}

fn print_force_drop_after(label: &str, path: &Path, verbose: bool) {
    let head = process::cleanup_read_git(path, &["rev-parse", "--verify", "HEAD"], verbose);
    if !head.success() {
        return;
    }
    let oid = head.stdout.trim();
    if !oid.is_empty() {
        say(format!("{label}: stays on commit {oid}"));
    }
}

fn force_drop_repo(
    inspection: &Inspection,
    label: &str,
    path: &Path,
    verbose: bool,
) -> Result<(), (i32, String)> {
    for line in force_drop_commit_lines(inspection, label) {
        say(&line);
    }
    if inspection.ahead > 0 && !inspection.upstream {
        say(format!(
            "{label}: ahead commits detected but no upstream configured; keeping local commits"
        ));
    }
    let actions = force_drop_actions(inspection);
    let mut stopped = false;
    let mut failure: Option<(i32, String)> = None;
    for action in &actions {
        if process::interrupted() {
            stopped = true;
            break;
        }
        say(format!("{label}: force-drop step"));
        let args: Vec<&str> = action.iter().map(String::as_str).collect();
        if !verbose {
            say(display_command(path, &args));
        }
        let result = process::write_git(path, &args, verbose);
        if !result.success() {
            let detail = result.detail();
            failure = Some((
                nonzero(result.code),
                format!("{label}: force-drop step failed{}", detail_suffix(&detail)),
            ));
            break;
        }
    }
    if !actions.is_empty() {
        print_force_drop_after(label, path, verbose);
    }
    if let Some(problem) = failure {
        return Err(problem);
    }
    if stopped || process::interrupted() {
        return Err((130, format!("{label}: interrupted")));
    }
    Ok(())
}
fn print_checkout_target(
    label: &str,
    desired: &str,
    primary_label: &str,
    target_branch: &str,
    fallback_branch: &str,
) {
    let extra = if label == primary_label {
        String::new()
    } else {
        format!(" (target={target_branch}, fallback={fallback_branch})")
    };
    say(format!("{label}: switching to {desired}{extra}"));
}

fn completion_line(count: usize, latest_enabled: bool) -> String {
    let suffix = if latest_enabled { " + latest sync" } else { "" };
    format!("Checkout complete for {count} repo(s){suffix}")
}

fn report_switched_status(repos: &[ChosenRepo], switched: &[bool], skipped: &[bool]) {
    for (index, repo) in repos.iter().enumerate() {
        if switched[index] {
            say(format!("{}: switched", repo.label));
        } else if skipped[index] {
            say(format!("{}: not switched (skipped)", repo.label));
        } else {
            say(format!("{}: not switched", repo.label));
        }
    }
}

fn detail_suffix(detail: &str) -> String {
    if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    }
}

fn nonzero(code: i32) -> i32 {
    if code <= 0 || code > 255 { 1 } else { code }
}

pub(crate) fn clamp_code(code: i32) -> u8 {
    if code <= 0 {
        1
    } else {
        u8::try_from(code).unwrap_or(1)
    }
}

/// Shared branch-creation preflight over the same repository inspection the
/// checkout command uses: repository root, `index.lock`, and an unfinished
/// merge, rebase, cherry-pick or revert.
pub(crate) fn preflight_branch_repository(
    path: &Path,
    label: &str,
    verbose: bool,
) -> Result<(), String> {
    let repo = ChosenRepo {
        label: label.to_owned(),
        path: path.to_path_buf(),
    };
    let inspection = inspect_repo(&repo, verbose)?;
    let operations = inspection.operation_labels();
    if !operations.is_empty() {
        return Err(format!(
            "{label}: Git operation in progress detected: {operations}"
        ));
    }
    Ok(())
}

pub(crate) fn branch_current(path: &Path, verbose: bool) -> Option<String> {
    current_branch(path, verbose)
}

pub(crate) fn branch_local_exists(path: &Path, branch: &str, verbose: bool) -> bool {
    branch_presence(path, branch, verbose).local
}

pub(crate) fn branch_worktree_owner(path: &Path, branch: &str, verbose: bool) -> Option<String> {
    other_worktree_owner(path, branch, verbose)
}

pub(crate) fn branch_file_collisions(
    path: &Path,
    target_ref: &str,
    verbose: bool,
) -> Result<Vec<String>, String> {
    local_path_collisions(path, target_ref, false, verbose)
}

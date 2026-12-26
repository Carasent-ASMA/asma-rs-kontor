//! `kontor git verify-pointers` and its singular aliases.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::catalog::RepoEntry;
use super::checkout::process::{self, say};
use super::pointer_fix::fix_candidates;
use super::pointer_targets::pointer_targets;
use super::pointer_tracker::{
    AHEAD_OF_ORIGIN, BEHIND_ORIGIN, DETACHED_HEAD, DIRTY, FETCH_FAILED, MISSING_REF, PATH_MISSING,
    PointerTracker, STATUS_FAILED, STATUS_MISSING, STATUS_OK, STATUS_PROBE_FAILED, STATUS_SKIPPED,
    VerifyResult,
};
use super::workspace::{self, Location, rev_count};

const DEFAULT_REMOTE: &str = "origin";
const DEFAULT_JOBS: u64 = 40;

struct Options {
    remote: String,
    branch: Option<String>,
    no_fetch: bool,
    fix: bool,
    strict: bool,
    registry_fallback: bool,
    jobs: u64,
    verbose_results: bool,
    scope: Option<String>,
    config_dir: Option<String>,
    project_root: Option<String>,
}

fn result(
    path: &str,
    status: &'static str,
    detail: impl Into<String>,
    counted: bool,
    reason: &'static str,
) -> VerifyResult {
    VerifyResult {
        path: path.to_owned(),
        status,
        detail: detail.into(),
        counted_as_checked: counted,
        reason,
    }
}

fn verify_one(
    root: &Path,
    entry: &RepoEntry,
    remote: &str,
    no_fetch: bool,
    strict: bool,
) -> VerifyResult {
    let branch_ref = format!("{remote}/{}", entry.branch);
    let remote_ref = format!("refs/remotes/{remote}/{}", entry.branch);
    let path = &entry.path;
    let checked = match workspace::checked_module_path(root, path) {
        Ok(checked) => checked,
        Err(reason) => return result(path, STATUS_MISSING, reason, false, PATH_MISSING),
    };
    match workspace::classify_module(&checked) {
        Location::Missing => {
            return result(path, STATUS_MISSING, "path missing", false, PATH_MISSING);
        }
        Location::Empty | Location::NotRepo | Location::OwnedOther => {
            return result(
                path,
                STATUS_MISSING,
                "not a module checkout; run `kontor sync`",
                false,
                PATH_MISSING,
            );
        }
        Location::OwnedSelf => {}
        Location::Unsafe(reason) => {
            return result(
                path,
                STATUS_MISSING,
                format!("not a module checkout ({reason}); run `kontor sync`"),
                false,
                PATH_MISSING,
            );
        }
    }
    let branch_probe = process::read_git(&checked, &["rev-parse", "--abbrev-ref", "HEAD"], false);
    let branch = if branch_probe.success() {
        branch_probe.stdout.trim().to_owned()
    } else {
        String::new()
    };
    if branch.is_empty() || branch == "HEAD" || branch == "unknown" {
        return result(path, STATUS_FAILED, "detached HEAD", true, DETACHED_HEAD);
    }
    let status_probe = process::read_git(&checked, &["status", "--porcelain"], false);
    if !status_probe.success() {
        return result(
            path,
            STATUS_FAILED,
            "git status failed",
            true,
            STATUS_PROBE_FAILED,
        );
    }
    let dirty = !status_probe.stdout.trim().is_empty();
    if dirty {
        let detail = format!("uncommitted changes on {branch}");
        if strict {
            return result(path, STATUS_FAILED, detail, true, DIRTY);
        }
        return result(
            path,
            STATUS_SKIPPED,
            format!("{detail} (skipped)"),
            true,
            DIRTY,
        );
    }
    if !no_fetch {
        let fetched = process::network_git(&checked, &["fetch", remote, &entry.branch], false);
        if !fetched.success() {
            return result(
                path,
                STATUS_FAILED,
                format!("fetch failed for {branch_ref}"),
                false,
                FETCH_FAILED,
            );
        }
    }
    let target = process::read_git(&checked, &["rev-parse", "--verify", &remote_ref], false);
    if !target.success() || target.stdout.trim().is_empty() {
        return result(
            path,
            STATUS_FAILED,
            format!("missing ref {branch_ref}"),
            false,
            MISSING_REF,
        );
    }
    let Some(ahead) = rev_count(&checked, &format!("{remote_ref}..HEAD")) else {
        return result(
            path,
            STATUS_FAILED,
            format!("cannot compare HEAD with {branch_ref}"),
            false,
            MISSING_REF,
        );
    };
    let Some(behind) = rev_count(&checked, &format!("HEAD..{remote_ref}")) else {
        return result(
            path,
            STATUS_FAILED,
            format!("cannot compare HEAD with {branch_ref}"),
            false,
            MISSING_REF,
        );
    };
    if ahead > 0 {
        return result(
            path,
            STATUS_FAILED,
            format!("{ahead} local commit(s) not on {branch_ref}"),
            true,
            AHEAD_OF_ORIGIN,
        );
    }
    if behind > 0 {
        return result(
            path,
            STATUS_FAILED,
            format!("{behind} commit(s) behind {branch_ref}"),
            true,
            BEHIND_ORIGIN,
        );
    }
    result(
        path,
        STATUS_OK,
        format!("up to date with {branch_ref}"),
        true,
        STATUS_OK,
    )
}

fn run_verification(
    root: &Path,
    entries: &[RepoEntry],
    remote: &str,
    no_fetch: bool,
    strict: bool,
    jobs: u64,
) -> Vec<Option<VerifyResult>> {
    workspace::parallel_map(entries, jobs, |_, entry| {
        verify_one(root, entry, remote, no_fetch, strict)
    })
}

fn execute(options: Options) -> ExitClass {
    process::install_interrupt_handler();
    let started = Instant::now();
    let change = if options.fix {
        super::WorkspaceChange::Change(options.scope.as_deref())
    } else {
        super::WorkspaceChange::Read
    };
    let workspace = match workspace::load_workspace(
        options.config_dir.as_deref(),
        options.project_root.as_deref(),
        change,
    ) {
        Ok(workspace) => workspace,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Local;
        }
    };
    let Some(base_branch) = workspace.settings.base_branch.clone() else {
        process::error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    if let Err(problem) = workspace::validate_remote(&options.remote) {
        process::error(problem);
        return ExitClass::Local;
    }
    let target_branch = options
        .branch
        .clone()
        .unwrap_or_else(|| base_branch.clone());
    if let Err(problem) = workspace::validate_branch(&target_branch) {
        process::error(problem);
        return ExitClass::Local;
    }
    let mut entries = match workspace::load_verification_entries(&workspace) {
        Ok(entries) => entries,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Unexpected;
        }
    };
    if entries.is_empty() {
        process::error("No modules found in workspace catalog");
        return ExitClass::Success;
    }
    let registry = workspace::load_registry(&workspace);
    let selected = match pointer_targets(
        &workspace.root,
        &entries,
        options.scope.as_deref(),
        &workspace.root_alias,
        registry.as_ref(),
        options.registry_fallback,
    ) {
        Ok((selected, warnings)) => {
            for warning in warnings {
                say(warning);
            }
            selected
        }
        Err(problem) => {
            process::error(problem);
            return ExitClass::Unexpected;
        }
    };
    if selected.is_empty() {
        process::error("No modules selected for verification");
        return ExitClass::Unexpected;
    }
    if target_branch != base_branch {
        for entry in &mut entries {
            entry.branch = target_branch.clone();
        }
    }
    let mut selected = selected;
    if target_branch != base_branch {
        for entry in &mut selected {
            entry.branch = target_branch.clone();
        }
    }
    let branches: BTreeSet<&str> = selected.iter().map(|entry| entry.branch.as_str()).collect();
    let branch_ref = if branches.len() == 1 {
        format!(
            "{}/{}",
            options.remote,
            branches.into_iter().next().unwrap_or("")
        )
    } else {
        format!("{}/<catalog branch>", options.remote)
    };
    let max_workers = options.jobs.max(1).min(selected.len() as u64).max(1);
    let mut tracker =
        PointerTracker::new(selected.len(), branch_ref.clone(), options.verbose_results);
    say(format!(
        "Module verification plan: repos={} branch={} fetch={} strict={} jobs={}",
        tracker.total,
        branch_ref,
        if options.no_fetch { "no" } else { "yes" },
        if options.strict { "yes" } else { "no" },
        max_workers
    ));
    tracker.emit_progress(true);
    let outcomes = run_verification(
        &workspace.root,
        &selected,
        &options.remote,
        options.no_fetch,
        options.strict,
        max_workers,
    );
    for (index, outcome) in outcomes.into_iter().enumerate() {
        match outcome {
            Some(value) => tracker.record_result(value),
            None => {
                let path = selected
                    .get(index)
                    .map(|entry| entry.path.as_str())
                    .unwrap_or("");
                tracker.record_internal_error(path, "interrupted");
            }
        }
    }
    tracker.emit_progress(true);
    if process::interrupted() {
        process::error("Verification interrupted");
        return ExitClass::Code(130);
    }
    let mut fixed = BTreeSet::new();
    if options.fix {
        let (fixed_paths, failed) = fix_candidates(
            &workspace.root,
            &selected,
            &tracker.fix_candidates,
            &options.remote,
        );
        fixed = fixed_paths;
        if !fixed.is_empty() {
            say(format!(
                "Auto-fix fast-forwarded {} module(s) to {branch_ref}; nothing was staged in {}",
                fixed.len(),
                workspace.root_alias
            ));
        }
        if !failed.is_empty() {
            say(format!(
                "Auto-fix left {} module(s) untouched",
                failed.len()
            ));
            for (path, detail) in failed.iter().take(10) {
                say(format!("{path}: {detail}"));
            }
            let remaining = failed.len().saturating_sub(10);
            if remaining > 0 {
                say(format!("...and {remaining} more untouched module(s)"));
            }
        }
    }
    tracker.remove_fixed(&fixed);
    tracker.emit_summary(
        &workspace.root,
        &workspace.root_alias,
        started.elapsed().as_secs_f64(),
        options.fix,
    );
    if tracker.checked == 0 && tracker.skipped_count == 0 && tracker.failures == 0 {
        process::error("No modules were verified");
        return ExitClass::Unexpected;
    }
    if tracker.failures > 0 {
        process::error(format!(
            "Module verification failed: {} issue(s)",
            tracker.failures
        ));
        return ExitClass::Unexpected;
    }
    say(format!(
        "Module verification passed for {} module(s)",
        tracker.checked
    ));
    ExitClass::Success
}

pub(crate) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    let options = Options {
        remote: workspace::option(matches, "remote").unwrap_or_else(|| DEFAULT_REMOTE.to_owned()),
        branch: workspace::option(matches, "branch"),
        no_fetch: matches.get_flag("no_fetch"),
        fix: matches.get_flag("fix"),
        strict: matches.get_flag("strict"),
        registry_fallback: matches.get_flag("registry_fallback"),
        jobs: matches
            .get_one::<u64>("jobs")
            .copied()
            .unwrap_or(DEFAULT_JOBS),
        verbose_results: matches.get_flag("verbose_results"),
        scope: workspace::repo_option(git_matches, matches),
        config_dir: workspace::option(matches, "config_dir"),
        project_root: workspace::option(matches, "project_root"),
    };
    execute(options)
}

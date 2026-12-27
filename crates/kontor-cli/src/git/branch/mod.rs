//! `kontor git checkout -b` and `kontor git branch create|list`.
//!
//! One implementation serves both spellings. It derives the publication branch
//! with `kontor-core`, reads Jira through the direct read-only client, fetches
//! only the configured base branch, and reuses the checkout command's repository
//! inspection, worktree-owner check and private-file protection.

mod completion;
mod hotpatch;

use std::path::Path;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::base::{self, DEFAULT_REMOTE, FetchFailure};
use super::checkout;
use super::checkout::process::{self, RunResult, display_command, error, say};
use super::checkout::selection;
use super::config;
use super::repo::{current_dir, infer_branch_scope, resolve_current_folder_repo, resolve_target};
use super::{jira, name};

pub(crate) use completion::{branch_type_candidates, hotpatch_version_candidates};

/// True when `git checkout` carries branch-create options without `-b`.
pub(crate) fn checkout_uses_branch_options(matches: &ArgMatches) -> bool {
    matches
        .try_get_one::<String>("from")
        .ok()
        .flatten()
        .is_some()
        || matches
            .try_get_one::<String>("from_hotpatch")
            .ok()
            .flatten()
            .is_some()
        || matches
            .try_get_one::<String>("title")
            .ok()
            .flatten()
            .is_some()
        || matches.get_flag("manual")
        || matches.get_flag("side_work")
        || matches
            .try_get_one::<String>("branch_type")
            .ok()
            .flatten()
            .is_some_and(|value| value != "auto")
}

/// Usage text when branch-create options are used on checkout without `-b`.
pub(crate) fn checkout_branch_options_error(matches: &ArgMatches) -> String {
    let config_dir = option(matches, "config_dir");
    let key = config::load_branch(config_dir.as_deref())
        .ok()
        .and_then(|(_, branch)| branch.tracker_project_key)
        .unwrap_or_else(|| "KEY".to_owned());
    format!(
        "Branch-create options on checkout require -b. Use `kontor git checkout -b --from {key}-3432`, `kontor git checkout -b --from-hotpatch 0.34.23`, `kontor git branch create --from {key}-3432`, or `kontor git branch create --from-hotpatch 0.34.23`."
    )
}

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
struct Options {
    from: Option<String>,
    from_hotpatch: Option<String>,
    branch_type: String,
    title: Option<String>,
    manual: bool,
    side_work: bool,
    dry_run: bool,
    verbose: bool,
    repo: Option<String>,
    config_dir: Option<String>,
    project_root: Option<String>,
}

fn parse_options(git_matches: &ArgMatches, matches: &ArgMatches) -> Options {
    Options {
        from: option(matches, "from"),
        from_hotpatch: option(matches, "from_hotpatch"),
        branch_type: option(matches, "branch_type").unwrap_or_else(|| "auto".to_owned()),
        title: option(matches, "title"),
        manual: matches.get_flag("manual"),
        side_work: matches.get_flag("side_work"),
        dry_run: matches.get_flag("dry_run"),
        verbose: matches.get_flag("verbose"),
        repo: repo_option(git_matches, matches),
        config_dir: option(matches, "config_dir"),
        project_root: option(matches, "project_root"),
    }
}

pub(crate) fn run_checkout_create(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    run_create(git_matches, matches, true)
}

pub(crate) fn run_branch_create(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    let options = parse_options(git_matches, matches);
    run_create_with(options, false, None)
}

pub(crate) fn run_branch_list(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    let config_dir = option(matches, "config_dir");
    let project_root = option(matches, "project_root");
    let repo = repo_option(git_matches, matches);
    let show_all = matches.get_flag("all");
    let verbose = matches
        .try_get_one::<bool>("verbose")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    process::install_interrupt_handler();
    let cwd = match current_dir() {
        Ok(path) => path,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let (settings, root, entries, root_alias) = match selection::load_workspace(
        config_dir.as_deref(),
        project_root.as_deref(),
        &cwd,
        super::WorkspaceChange::Read,
    ) {
        Ok(loaded) => loaded,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let scope = match repo.or_else(|| infer_branch_scope(&root, &entries, &root_alias, &cwd)) {
        Some(scope) => scope,
        None => {
            error("Missing branch target context");
            say("Use: kontor git --repo <context> branch list");
            return ExitClass::Unexpected;
        }
    };
    let (_, expected, entry) = match resolve_target(&scope, &root, &entries, &root_alias, &settings)
    {
        Ok(target) => target,
        Err(problem) => {
            error(problem);
            return ExitClass::Unexpected;
        }
    };
    let repo_path = resolve_current_folder_repo(&cwd, expected, entry.as_ref());
    let mut args = vec!["branch"];
    if show_all {
        args.push("-a");
    }
    let result = process::read_git(&repo_path, &args, verbose);
    if !result.success() {
        error("Failed to list branches");
        let detail = result.detail();
        if !detail.is_empty() {
            say(detail);
        }
        return ExitClass::Code(checkout::clamp_code(result.code));
    }
    let output = result.stdout.trim();
    if output.is_empty() {
        say("No branches found");
    } else {
        for line in output.lines() {
            say(line);
        }
    }
    ExitClass::Success
}

fn run_create(git_matches: &ArgMatches, matches: &ArgMatches, from_checkout: bool) -> ExitClass {
    let options = parse_options(git_matches, matches);
    let checkout_target = if from_checkout {
        matches.get_one::<String>("branch").cloned()
    } else {
        None
    };
    run_create_with(options, from_checkout, checkout_target)
}

enum CreateSource {
    Issue(String),
    Hotpatch(String),
}

fn run_create_with(
    options: Options,
    from_checkout: bool,
    checkout_target: Option<String>,
) -> ExitClass {
    process::install_interrupt_handler();
    if from_checkout
        && checkout_target
            .as_deref()
            .is_some_and(|branch| !branch.trim().is_empty())
    {
        let key = config::load_branch(options.config_dir.as_deref())
            .ok()
            .and_then(|(_, branch)| branch.tracker_project_key)
            .unwrap_or_else(|| "KEY".to_owned());
        error(format!(
            "Do not pass a checkout target branch when using checkout -b. Use --from {key}-3432 instead."
        ));
        return ExitClass::Local;
    }

    let issue_source = options
        .from
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let hotpatch_version = match options
        .from_hotpatch
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => match hotpatch::normalize_hotpatch_version(raw) {
            Ok(version) => Some(version),
            Err(problem) => {
                error(problem);
                return ExitClass::Local;
            }
        },
        None => None,
    };
    let source = match (issue_source, hotpatch_version) {
        (Some(issue), None) => CreateSource::Issue(issue),
        (None, Some(version)) => CreateSource::Hotpatch(version),
        _ => {
            error("Exactly one of --from or --from-hotpatch is required");
            return ExitClass::Local;
        }
    };
    if matches!(&source, CreateSource::Hotpatch(_))
        && (options.branch_type != "auto" || options.title.is_some() || options.manual)
    {
        error("--from-hotpatch only supports --dry-run and --verbose");
        return ExitClass::Local;
    }

    let cwd = match current_dir() {
        Ok(path) => path,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let (settings, branch_config, root, entries, root_alias) =
        match selection::load_branch_workspace(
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
    if let Err(problem) = name::validate_cli_type(&branch_config, &options.branch_type) {
        error(problem);
        return ExitClass::Local;
    }
    let scope = match options
        .repo
        .clone()
        .or_else(|| infer_branch_scope(&root, &entries, &root_alias, &cwd))
    {
        Some(scope) => scope,
        None => {
            error("Missing branch target context");
            say("Use: kontor git --repo <context> checkout -b --from <KEY>");
            return ExitClass::Unexpected;
        }
    };
    let (label, expected, entry) =
        match resolve_target(&scope, &root, &entries, &root_alias, &settings) {
            Ok(target) => target,
            Err(problem) => {
                error(problem);
                return ExitClass::Unexpected;
            }
        };
    let repo_path = resolve_current_folder_repo(&cwd, expected, entry.as_ref());

    // Every safety preflight runs before Jira's branch name can trigger a fetch
    // or switch: repository root, index.lock and unfinished operations here.
    if let Err(problem) = checkout::preflight_branch_repository(&repo_path, &label, options.verbose)
    {
        error(problem);
        return ExitClass::Unexpected;
    }
    if process::interrupted() {
        error("Branch creation interrupted");
        return ExitClass::Code(130);
    }

    let issue_source = match source {
        CreateSource::Hotpatch(version) => {
            return run_hotpatch_create(
                &repo_path,
                &label,
                &version,
                options.dry_run,
                options.verbose,
            );
        }
        CreateSource::Issue(issue_source) => issue_source,
    };
    if branch_config.branch_types.is_none() {
        error("project.branch.types is missing");
        return ExitClass::Local;
    }
    let issue = match jira::resolve_issue(
        &branch_config,
        &issue_source,
        &options.branch_type,
        options.title.as_deref(),
        options.manual,
    ) {
        Ok(issue) => issue,
        Err(class) => return class,
    };
    if process::interrupted() {
        error("Branch creation interrupted");
        return ExitClass::Code(130);
    }
    let effective_type = name::resolve_branch_type(
        &options.branch_type,
        &issue,
        branch_config.branch_types.as_deref().unwrap_or(&[]),
    );
    let effective_title = match options.title.as_deref() {
        Some(title) if !title.is_empty() => title,
        _ => issue.summary.as_str(),
    };
    let branch_name =
        match name::build_branch_name(&branch_config, &effective_type, &issue.key, effective_title)
        {
            Ok(branch_name) => branch_name,
            Err(problem) => {
                error(format!("Branch creation blocked by policy: {problem}"));
                for line in name::policy_hint_lines(&branch_config) {
                    say(line);
                }
                return ExitClass::Unexpected;
            }
        };
    say(format!("Branch name: {branch_name}"));
    say(format!(
        "Jira: {} · {} · {}",
        jira::safe_text(&issue.key),
        jira::safe_text(&issue.issue_type),
        jira::safe_text(&issue.summary)
    ));

    if checkout::branch_local_exists(&repo_path, &branch_name, options.verbose) {
        if let Err(class) = check_worktree_owner(&repo_path, &label, &branch_name, options.verbose)
        {
            return class;
        }
        let class = switch_existing(
            &repo_path,
            &label,
            &branch_name,
            options.dry_run,
            options.verbose,
        );
        if class == ExitClass::Success {
            say(format!("Branch ready in 1 repo(s): {branch_name}"));
            if !options.dry_run
                && !options.side_work
                && let Some(read) = issue.read.as_ref()
            {
                crate::session::hook_after_branch(&branch_config, read);
            }
        }
        return class;
    }

    let Some(base_branch) = settings.base_branch.clone() else {
        error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    let source = match base::fetch_base_commit(
        &repo_path,
        &base_branch,
        options.dry_run,
        options.verbose,
        "task branch",
    ) {
        Ok(commit) => commit,
        Err(FetchFailure::Interrupted) => {
            error("Branch creation interrupted");
            return ExitClass::Code(130);
        }
        Err(FetchFailure::Message(problem)) => {
            error(problem);
            return ExitClass::Unexpected;
        }
    };
    if process::interrupted() {
        error("Branch creation interrupted");
        return ExitClass::Code(130);
    }
    let class = create_new_branch(
        &repo_path,
        &label,
        &branch_name,
        &source,
        options.dry_run,
        options.verbose,
    );
    if class == ExitClass::Success {
        say(format!("Branch ready in 1 repo(s): {branch_name}"));
        if !options.dry_run
            && !options.side_work
            && let Some(read) = issue.read.as_ref()
        {
            crate::session::hook_after_branch(&branch_config, read);
        }
    }
    class
}

fn run_hotpatch_create(
    repo_path: &Path,
    label: &str,
    version: &str,
    dry_run: bool,
    verbose: bool,
) -> ExitClass {
    let branch_name = hotpatch::build_hotpatch_branch_name(version);
    if checkout::branch_local_exists(repo_path, &branch_name, verbose) {
        if let Err(class) = check_worktree_owner(repo_path, label, &branch_name, verbose) {
            return class;
        }
        say(format!("Branch name: {branch_name}"));
        let class = switch_existing(repo_path, label, &branch_name, dry_run, verbose);
        if class == ExitClass::Success {
            say(format!("Branch ready: {branch_name}"));
        }
        return class;
    }
    let tag_ref =
        match hotpatch::ensure_hotpatch_tag_available(repo_path, version, dry_run, verbose) {
            Ok(tag) => tag,
            Err(hotpatch::Error::Interrupted) => {
                error("Branch creation interrupted");
                return ExitClass::Code(130);
            }
            Err(hotpatch::Error::Message(problem)) => {
                error(problem);
                return ExitClass::Unexpected;
            }
        };
    if process::interrupted() {
        error("Branch creation interrupted");
        return ExitClass::Code(130);
    }
    let tag_display = tag_ref.strip_prefix("refs/tags/").unwrap_or(&tag_ref);
    say(format!("Hotpatch tag: {tag_display}"));
    say(format!("Branch name: {branch_name}"));
    let class = create_new_branch(repo_path, label, &branch_name, &tag_ref, dry_run, verbose);
    if class == ExitClass::Success {
        say(format!("Branch ready: {branch_name}"));
    }
    class
}

fn check_worktree_owner(
    repo_path: &Path,
    label: &str,
    branch: &str,
    verbose: bool,
) -> Result<(), ExitClass> {
    if checkout::branch_current(repo_path, verbose).as_deref() == Some(branch) {
        return Ok(());
    }
    if let Some(owner) = checkout::branch_worktree_owner(repo_path, branch, verbose) {
        error(format!(
            "{label}: branch '{branch}' is already checked out in another worktree ({owner})"
        ));
        return Err(ExitClass::Unexpected);
    }
    Ok(())
}

fn switch_existing(
    repo_path: &Path,
    label: &str,
    branch: &str,
    dry_run: bool,
    verbose: bool,
) -> ExitClass {
    say(format!("Repo: {label}"));
    let already_on = checkout::branch_current(repo_path, verbose).as_deref() == Some(branch);
    if !already_on {
        let reference = format!("refs/heads/{branch}");
        match checkout::branch_file_collisions(repo_path, &reference, verbose) {
            Ok(collisions) if !collisions.is_empty() => {
                error(collision_message(label, branch, &collisions));
                return ExitClass::Unexpected;
            }
            Ok(_) => {}
            Err(problem) => {
                error(format!(
                    "{label}: failed to check existing local files against '{branch}': {problem}"
                ));
                return ExitClass::Unexpected;
            }
        }
    }
    let args = [
        "switch",
        "--no-recurse-submodules",
        "--no-overwrite-ignore",
        "--",
        branch,
    ];
    if dry_run {
        say(display_command(repo_path, &args));
        return ExitClass::Success;
    }
    if process::interrupted() {
        error(format!(
            "{label}: interrupted before switching to '{branch}'"
        ));
        return ExitClass::Code(130);
    }
    let result = process::write_git(repo_path, &args, verbose);
    finish_switch(&result, repo_path, label, branch, verbose, "switched to")
}

fn create_new_branch(
    repo_path: &Path,
    label: &str,
    branch: &str,
    source: &str,
    dry_run: bool,
    verbose: bool,
) -> ExitClass {
    say(format!("Repo: {label}"));
    if !dry_run {
        match checkout::branch_file_collisions(repo_path, source, verbose) {
            Ok(collisions) if !collisions.is_empty() => {
                error(collision_message(label, branch, &collisions));
                return ExitClass::Unexpected;
            }
            Ok(_) => {}
            Err(problem) => {
                error(format!(
                    "{label}: failed to check existing local files against '{branch}': {problem}"
                ));
                return ExitClass::Unexpected;
            }
        }
    }
    let args = [
        "switch",
        "--no-recurse-submodules",
        "--no-overwrite-ignore",
        "--no-guess",
        "--no-track",
        "-c",
        branch,
        source,
    ];
    if dry_run {
        say(display_command(repo_path, &args));
        return ExitClass::Success;
    }
    if process::interrupted() {
        error(format!("{label}: interrupted before creating '{branch}'"));
        return ExitClass::Code(130);
    }
    let result = process::write_git(repo_path, &args, verbose);
    finish_switch(
        &result,
        repo_path,
        label,
        branch,
        verbose,
        "created and switched to",
    )
}

fn finish_switch(
    result: &RunResult,
    repo_path: &Path,
    label: &str,
    branch: &str,
    verbose: bool,
    verb: &str,
) -> ExitClass {
    if result.success() {
        if process::interrupted() {
            error(format!(
                "{label}: interrupted after switching to '{branch}'"
            ));
            return ExitClass::Code(130);
        }
        return ExitClass::Success;
    }
    let detail = result.detail();
    let suffix = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    if checkout::branch_current(repo_path, verbose).as_deref() == Some(branch) {
        error(format!(
            "{label}: {verb} '{branch}' but a hook failed{suffix}"
        ));
    } else {
        error(format!(
            "{label}: failed to create or switch branch{suffix}"
        ));
    }
    ExitClass::Code(checkout::clamp_code(result.code))
}

fn collision_message(label: &str, branch: &str, collisions: &[String]) -> String {
    let shown: Vec<&str> = collisions.iter().take(5).map(String::as_str).collect();
    let mut message = format!(
        "{label}: these files are not in Git here and would be overwritten by branch '{branch}': {}",
        shown.join(", ")
    );
    if collisions.len() > shown.len() {
        message.push_str(&format!(" (and {} more)", collisions.len() - shown.len()));
    }
    message.push_str("; move or commit them before creating the branch");
    message
}

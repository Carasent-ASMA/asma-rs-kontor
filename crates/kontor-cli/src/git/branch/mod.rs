//! `kontor git checkout -b` and `kontor git branch create|list`.
//!
//! One implementation serves both spellings. It derives the publication branch
//! with `kontor-core`, reads Jira through the direct read-only client, fetches
//! only the configured base branch, and reuses the checkout command's repository
//! inspection, worktree-owner check and private-file protection.

mod completion;
mod hotpatch;
mod jira;
mod name;

pub(crate) use jira::session_jira;

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::ArgMatches;
use kontor_core::branch::BranchType;

use crate::output::ExitClass;

use super::checkout;
use super::checkout::process::{self, RunResult, display_command, error, say};
use super::checkout::selection;
use super::config;

const DEFAULT_REMOTE: &str = "origin";

pub(crate) use completion::{
    branch_type_candidates, hotpatch_version_candidates, issue_candidates,
};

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
    let (settings, root, entries, root_alias) =
        match selection::load_workspace(config_dir.as_deref(), project_root.as_deref(), &cwd) {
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
    let effective_type = resolve_branch_type(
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
        jira::sanitize(&issue.key),
        jira::sanitize(&issue.issue_type),
        jira::sanitize(&issue.summary)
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
        }
        return class;
    }

    let Some(base_branch) = settings.base_branch.clone() else {
        error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    let source = match fetch_base_commit(&repo_path, &base_branch, options.dry_run, options.verbose)
    {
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

fn current_dir() -> Result<PathBuf, &'static str> {
    std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .map_err(|_| "the current folder cannot be read")
}

fn resolve_target(
    scope: &str,
    root: &Path,
    entries: &[super::catalog::RepoEntry],
    root_alias: &str,
    settings: &super::config::Settings,
) -> Result<(String, PathBuf, Option<super::catalog::RepoEntry>), String> {
    if selection::is_root_scope(scope, root_alias) {
        return Ok((root_alias.to_owned(), root.to_path_buf(), None));
    }
    let Some(entry) =
        selection::resolve_single_entry(scope, entries, root, &settings.worktree_root)
    else {
        return Err(format!("Submodule not found (or ambiguous): {scope}"));
    };
    let label = entry.path.clone();
    let expected = if entry.path == "." {
        root.to_path_buf()
    } else {
        root.join(&entry.path)
    };
    Ok((label, expected, Some(entry)))
}

fn resolve_current_folder_repo(
    cwd: &Path,
    expected: PathBuf,
    entry: Option<&super::catalog::RepoEntry>,
) -> PathBuf {
    let expected = expected.canonicalize().unwrap_or(expected);
    let Some(current_root) = git_toplevel(cwd) else {
        return expected;
    };
    if current_root == expected || same_repo(&current_root, &expected, entry) {
        return current_root;
    }
    expected
}

fn git_toplevel(path: &Path) -> Option<PathBuf> {
    let output = super::gitcmd::worktree_stdout(path, &["rev-parse", "--show-toplevel"])?;
    let value = output.trim();
    if value.is_empty() {
        return None;
    }
    Some(
        Path::new(value)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(value)),
    )
}

fn git_common_dir(path: &Path) -> Option<PathBuf> {
    let output = super::gitcmd::worktree_stdout(path, &["rev-parse", "--git-common-dir"])?;
    let value = output.trim();
    if value.is_empty() {
        return None;
    }
    let relative = Path::new(value);
    let resolved = if relative.is_absolute() {
        relative.to_path_buf()
    } else {
        path.join(relative)
    };
    Some(resolved.canonicalize().unwrap_or(resolved))
}

fn same_repo(current: &Path, expected: &Path, entry: Option<&super::catalog::RepoEntry>) -> bool {
    if let (Some(left), Some(right)) = (git_common_dir(current), git_common_dir(expected))
        && left == right
    {
        return true;
    }
    let current_urls = remote_urls(current);
    if current_urls.is_empty() {
        return false;
    }
    let expected_urls = remote_urls(expected);
    let entry_url = entry
        .map(|entry| normalize_git_url(&entry.url))
        .filter(|value| !value.is_empty());
    current_urls.iter().any(|url| {
        expected_urls.contains(url)
            || entry_url
                .as_deref()
                .is_some_and(|configured| configured == url.as_str())
    })
}

fn remote_urls(path: &Path) -> std::collections::BTreeSet<String> {
    let mut urls = std::collections::BTreeSet::new();
    let Some(output) = super::gitcmd::worktree_stdout(path, &["remote", "-v"]) else {
        return urls;
    };
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 {
            let normalized = normalize_git_url(parts[1]);
            if !normalized.is_empty() {
                urls.insert(normalized);
            }
        }
    }
    urls
}

fn normalize_git_url(url: &str) -> String {
    let mut value = url.trim().to_lowercase();
    value = value.strip_suffix(".git").unwrap_or(&value).to_owned();
    if let Some(rest) = value.strip_prefix("git@") {
        value = rest.replacen(':', "/", 1);
    } else if let Some(rest) = value.strip_prefix("https://") {
        value = strip_url_user(rest);
    } else if let Some(rest) = value.strip_prefix("http://") {
        value = strip_url_user(rest);
    }
    value.trim_matches('/').to_owned()
}

fn strip_url_user(value: &str) -> String {
    match value.split_once('@') {
        Some((_, rest)) => rest.to_owned(),
        None => value.to_owned(),
    }
}

fn infer_branch_scope(
    root: &Path,
    entries: &[super::catalog::RepoEntry],
    root_alias: &str,
    cwd: &Path,
) -> Option<String> {
    if let Some(scope) = super::scope::infer_from_cwd(root, entries, root_alias) {
        return Some(scope);
    }
    let detected = git_toplevel(cwd)?;
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut candidate_entries: Vec<(String, PathBuf)> =
        vec![(".".to_owned(), canonical_root.clone())];
    for entry in entries {
        let path = if entry.path == "." {
            canonical_root.clone()
        } else {
            root.join(&entry.path)
                .canonicalize()
                .unwrap_or_else(|_| root.join(&entry.path))
        };
        candidate_entries.push((entry.path.clone(), path));
    }
    for (path_key, path) in &candidate_entries {
        if *path == detected {
            return Some(if path_key == "." {
                root_alias.to_owned()
            } else {
                path_key.clone()
            });
        }
    }
    if let Some(common) = git_common_dir(&detected) {
        for (path_key, path) in &candidate_entries {
            if git_common_dir(path).as_ref() == Some(&common) {
                return Some(if path_key == "." {
                    root_alias.to_owned()
                } else {
                    path_key.clone()
                });
            }
        }
    }
    let current_urls = remote_urls(&detected);
    if !current_urls.is_empty() {
        for entry in entries {
            let configured = normalize_git_url(&entry.url);
            if !configured.is_empty() && current_urls.contains(&configured) {
                return Some(if entry.path == "." {
                    root_alias.to_owned()
                } else {
                    entry.path.clone()
                });
            }
        }
    }
    let repo_name = detected
        .file_name()
        .and_then(OsStr::to_str)
        .map(str::trim)
        .map(str::to_lowercase)?;
    let mut matches = std::collections::BTreeSet::new();
    for entry in entries {
        let candidates = [
            entry.path.to_lowercase(),
            entry.repo_name().to_lowercase(),
            Path::new(&entry.path)
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or("")
                .to_lowercase(),
        ];
        if candidates.contains(&repo_name) {
            matches.insert(entry.path.clone());
        }
    }
    if matches.len() == 1 {
        return matches.into_iter().next();
    }
    None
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

fn resolve_branch_type(
    branch_type: &str,
    issue: &jira::JiraIssue,
    allowed: &[BranchType],
) -> String {
    if branch_type != "auto" {
        return branch_type.to_owned();
    }
    let fallback = allowed
        .first()
        .map(|kind| kind.as_str().to_owned())
        .unwrap_or_else(|| "feat".to_owned());
    let lowered = issue.issue_type.to_lowercase();
    if lowered.contains("bug") {
        return if allowed.contains(&BranchType::Fix) {
            "fix".to_owned()
        } else {
            fallback
        };
    }
    if lowered.contains("release") {
        return "releases".to_owned();
    }
    if lowered.contains("task") || lowered.contains("chore") {
        return if allowed.contains(&BranchType::Chore) {
            "chore".to_owned()
        } else {
            fallback
        };
    }
    if allowed.contains(&BranchType::Feat) {
        "feat".to_owned()
    } else {
        fallback
    }
}

enum FetchFailure {
    Interrupted,
    Message(String),
}

const MAX_FETCH_ATTEMPTS: u32 = 4;
const RETRY_DELAY_MS: u64 = 100;
const RETRYABLE_FETCH_MARKERS: &[&str] = &["cannot lock ref", "unable to update local ref"];

fn fetch_base_commit(
    repo_path: &Path,
    base_branch: &str,
    dry_run: bool,
    verbose: bool,
) -> Result<String, FetchFailure> {
    let tracking_ref = format!("refs/remotes/{DEFAULT_REMOTE}/{base_branch}");
    let refspec = format!("refs/heads/{base_branch}:{tracking_ref}");
    let args = [
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        DEFAULT_REMOTE,
        refspec.as_str(),
    ];
    if dry_run {
        say(display_command(repo_path, &args));
        return Ok(tracking_ref);
    }
    let mut last: Option<RunResult> = None;
    for attempt in 1..=MAX_FETCH_ATTEMPTS {
        if process::interrupted() {
            return Err(FetchFailure::Interrupted);
        }
        let result = process::network_git(repo_path, &args, verbose);
        if result.interrupted || process::interrupted() {
            return Err(FetchFailure::Interrupted);
        }
        if result.success() {
            let revision = format!("{tracking_ref}^{{commit}}");
            let resolved =
                process::read_git(repo_path, &["rev-parse", "--verify", &revision], false);
            let commit = resolved.stdout.trim().to_owned();
            if !resolved.success()
                || commit.len() != 40
                || !commit
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(FetchFailure::Message(format!(
                    "Cannot resolve the freshly fetched {base_branch} commit"
                )));
            }
            return Ok(commit);
        }
        let retryable = RETRYABLE_FETCH_MARKERS
            .iter()
            .any(|marker| result.stderr.to_lowercase().contains(marker));
        last = Some(result);
        if !retryable || attempt == MAX_FETCH_ATTEMPTS {
            break;
        }
        std::thread::sleep(Duration::from_millis(RETRY_DELAY_MS * u64::from(attempt)));
    }
    let detail = last
        .as_ref()
        .map(|result| bounded_fetch_error(&result.stderr))
        .unwrap_or_default();
    let mut message =
        format!("Cannot create task branch: failed to refresh {DEFAULT_REMOTE}/{base_branch}");
    if !detail.is_empty() {
        message.push_str(&format!(". git fetch failed:\n{detail}"));
        message.push_str("\nResolve the git error above, then retry.");
    } else {
        message.push_str("\nCheck origin and network access, then retry.");
    }
    Err(FetchFailure::Message(message))
}

fn bounded_fetch_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let tail = lines[lines.len().saturating_sub(8)..].join("\n");
    let bounded: String = if tail.chars().count() > 1200 {
        let tail_chars: Vec<char> = tail.chars().collect();
        format!(
            "...{}",
            tail_chars[tail_chars.len() - 1200..]
                .iter()
                .collect::<String>()
        )
    } else {
        tail
    };
    redact_url_credentials(&bounded)
}

fn redact_url_credentials(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find("://") {
        result.push_str(&rest[..index + 3]);
        rest = &rest[index + 3..];
        let credential_len = rest.find(|character: char| {
            character == '@' || character == '/' || character.is_whitespace()
        });
        if let Some(at) = credential_len
            && rest.as_bytes().get(at) == Some(&b'@')
            && at > 0
        {
            result.push_str("***@");
            rest = &rest[at + 1..];
        }
    }
    result.push_str(rest);
    result
}

pub(crate) fn run_future<F: Future>(future: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| handle.block_on(future))
        }
        _ => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread Tokio runtime");
            runtime.block_on(future)
        }
    }
}

pub(crate) async fn run_future_interruptible<F: Future>(
    future: F,
) -> Result<F::Output, Interrupted> {
    tokio::select! {
        result = future => Ok(result),
        _ = wait_interrupted() => Err(Interrupted),
    }
}

pub(crate) struct Interrupted;

async fn wait_interrupted() {
    while !process::interrupted() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

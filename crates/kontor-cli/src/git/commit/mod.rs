//! `kontor git commit`: commit exactly the chosen files in one repository and
//! optionally publish the branch to its own remote branch.

mod attestation;
mod checks;
mod message;
mod process;
mod push;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use kontor_core::branch::BranchName;

use crate::output::ExitClass;

use super::catalog::RepoEntry;
use super::checkout;
use super::checkout::process::{
    display_command, error as checkout_error, install_interrupt_handler, say as checkout_say,
};
use super::checkout::selection;
use super::config::{BranchSettings, Settings};
use super::repo;

const MAX_SHOWN_FILES: usize = 20;
const MAX_STAGING_PATHS: usize = 400;

pub(super) fn say(text: impl std::fmt::Display) {
    checkout_say(text);
}

pub(super) fn error(text: impl std::fmt::Display) {
    checkout_error(text);
}

pub(super) fn warn(text: impl std::fmt::Display) {
    say(format!("Warning: {text}"));
}

fn clamp_code(code: i32) -> u8 {
    if code <= 0 {
        1
    } else {
        u8::try_from(code).unwrap_or(1)
    }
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
    message: Option<String>,
    include_unstaged: bool,
    include_untracked: bool,
    push: bool,
    allow_protected_push: bool,
    without_attestation: bool,
    skip_jira_key: bool,
    force_release: bool,
    skip_build: bool,
    dry_run: bool,
    verbose: bool,
    show_commands: bool,
    repo: Option<String>,
    config_dir: Option<String>,
    project_root: Option<String>,
}

fn parse_options(git_matches: &ArgMatches, matches: &ArgMatches) -> Options {
    Options {
        message: option(matches, "message"),
        include_unstaged: matches.get_flag("include_unstaged"),
        include_untracked: matches.get_flag("include_untracked"),
        push: matches.get_flag("push"),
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
    }
}

#[derive(Debug, Clone)]
struct Target {
    label: String,
    path: PathBuf,
}

struct PushPlan {
    upstream: push::BranchUpstream,
    targets: Vec<push::PushTarget>,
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

fn resolve_repository(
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

fn is_protected_branch(branch: &str, base_branch: Option<&str>) -> bool {
    matches!(branch, "main" | "master") || base_branch == Some(branch)
}

fn is_release_branch(branch: &str) -> bool {
    let Some(rest) = branch.strip_prefix("releases/v") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn validate_publication_branch(
    branch: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
) -> Result<(), String> {
    if is_release_branch(branch) {
        return Ok(());
    }
    let name = BranchName::parse(branch).map_err(|refusal| refusal.rule().to_owned())?;
    let types = branch_settings
        .branch_rules
        .as_ref()
        .map(|rules| rules.types.as_slice())
        .or(branch_settings.branch_types.as_deref());
    if let Some(types) = types
        && !types.contains(&name.branch_type())
    {
        return Err(
            "branch_type_unknown: the branch type must be one selected by project.branch.types"
                .to_owned(),
        );
    }
    if let Some(key) = name.key() {
        let expected = branch_settings
            .tracker_project_key
            .as_deref()
            .or(project_key);
        if let Some(expected) = expected {
            let prefix = key
                .as_str()
                .split_once('-')
                .map(|(prefix, _)| prefix)
                .unwrap_or("");
            if prefix != expected {
                return Err(
                    "branch_binding_mismatch: the branch key is not a key of the configured tracker project"
                        .to_owned(),
                );
            }
        }
    }
    Ok(())
}

fn branch_policy_hints(branch_settings: &BranchSettings, project_key: Option<&str>) -> Vec<String> {
    let project = branch_settings
        .tracker_project_key
        .as_deref()
        .or(project_key)
        .unwrap_or("KEY");
    let types = branch_settings
        .branch_rules
        .as_ref()
        .map(|rules| rules.types.as_slice())
        .or(branch_settings.branch_types.as_deref())
        .unwrap_or(&[]);
    let shown = types
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        format!("Expected: <type>/{project}-<number>-<slug> (types: {shown})"),
        format!(
            "Create it deterministically: kontor git --repo <context> checkout -b --from {project}-<number>"
        ),
        "Hotpatch lines are the only keyless form: releases/v<major>.<minor>.<patch>".to_owned(),
    ]
}

fn escape_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn preview_os_command(repo: &Path, args: &[OsString]) -> String {
    let strings: Vec<String> = args
        .iter()
        .map(|arg| escape_text(&arg.to_string_lossy()))
        .collect();
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    display_command(repo, &refs)
}

fn commit_args(message: &str) -> Vec<OsString> {
    vec![
        OsString::from("commit"),
        OsString::from("-m"),
        OsString::from(message),
    ]
}

fn commit_preview(repo: &Path, message: &str) -> String {
    let preview_message = if message.contains('\n') {
        format!("{} [body omitted]", message::first_line(message))
    } else {
        message.to_owned()
    };
    preview_os_command(repo, &commit_args(&preview_message))
}

fn stage_commands(selection: &checks::Selection) -> Vec<Vec<OsString>> {
    let mut commands = Vec::new();
    for chunk in selection.tracked_to_stage.chunks(MAX_STAGING_PATHS) {
        let mut args: Vec<OsString> = ["add", "--update", "--"]
            .iter()
            .map(OsString::from)
            .collect();
        for path in chunk {
            args.push(process::os_string(path));
        }
        commands.push(args);
    }
    for chunk in selection.untracked_to_stage.chunks(MAX_STAGING_PATHS) {
        let mut args: Vec<OsString> = ["add", "--"].iter().map(OsString::from).collect();
        for path in chunk {
            args.push(process::os_string(path));
        }
        commands.push(args);
    }
    commands
}

fn push_previews(repo: &Path, targets: &[push::PushTarget]) -> Vec<String> {
    targets
        .iter()
        .map(|target| {
            let args: Vec<&str> = target.args.iter().map(String::as_str).collect();
            display_command(repo, &args)
        })
        .collect()
}

fn print_repository_branch(label: &str, branch: &str) {
    say(format!("Repository: {label}"));
    say(format!("Branch: {branch}"));
}

fn print_selected_files(selected: &[Vec<u8>]) {
    say(format!("Selected files ({}):", selected.len()));
    for path in selected.iter().take(MAX_SHOWN_FILES) {
        say(format!("  {}", checks::display_path(path)));
    }
    if selected.len() > MAX_SHOWN_FILES {
        say(format!(
            "  ... and {} more",
            selected.len() - MAX_SHOWN_FILES
        ));
    }
}

fn print_commit_message(message: &str) {
    say("Commit message:");
    for line in message.lines() {
        say(format!("  {line}"));
    }
}

fn print_working_tree(repo: &Path, label: &str, verbose: bool, after_commit: bool) {
    let Ok(lines) = checks::remaining_status(repo, verbose) else {
        return;
    };
    if lines.is_empty() {
        return;
    }
    if after_commit {
        say(format!("Working tree after commit in {label}:"));
    } else {
        say("Files as left by Git:");
    }
    for line in lines.iter().take(MAX_SHOWN_FILES) {
        say(format!("  {line}"));
    }
    if lines.len() > MAX_SHOWN_FILES {
        say(format!("  ... and {} more", lines.len() - MAX_SHOWN_FILES));
    }
}

fn report_problem(problem: &str) {
    let redacted = process::redact_url_credentials(problem);
    for line in redacted.lines() {
        error(line);
    }
}

fn interrupted_before_change() -> ExitClass {
    error("Commit interrupted before any change");
    ExitClass::Code(130)
}

fn restore_note(options: &Options) -> &'static str {
    if options.include_unstaged || options.include_untracked {
        "Index restored to its state before the command (--include-* staging was rolled back)"
    } else {
        "Index restored to its state before the command"
    }
}

struct IndexRestoreGuard {
    backup: checks::IndexBackup,
    armed: bool,
}

impl Drop for IndexRestoreGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.backup.restore();
        }
    }
}

fn restore_index(guard: &mut IndexRestoreGuard) -> Result<(), String> {
    let result = guard.backup.restore();
    if result.is_ok() {
        guard.armed = false;
    }
    result
}

fn run_failed_commit(
    target: &Target,
    options: &Options,
    mut guard: IndexRestoreGuard,
    outcome: process::Outcome,
    interrupted: bool,
) -> ExitClass {
    let restore = restore_index(&mut guard);
    match restore {
        Ok(()) => say(restore_note(options)),
        Err(problem) => error(&problem),
    }
    if interrupted || outcome.interrupted || checkout::process::interrupted() {
        error(format!(
            "Commit interrupted in {}; no commit was created",
            target.label
        ));
        print_working_tree(&target.path, &target.label, options.verbose, false);
        return ExitClass::Code(130);
    }
    let code = if outcome.code == 0 {
        1
    } else {
        clamp_code(outcome.code)
    };
    error(format!("Commit failed in {}", target.label));
    for line in outcome.detail_lines(8) {
        say(format!("  {line}"));
    }
    if outcome.timed_out {
        say("Reason: the Git command timed out");
    }
    say("Next: resolve the failure above; your changes and index are unchanged");
    print_working_tree(&target.path, &target.label, options.verbose, false);
    ExitClass::Code(code)
}

#[allow(clippy::too_many_arguments)]
fn run_push_only(
    target: &Target,
    branch: &str,
    sha: &str,
    plan: &PushPlan,
    options: &Options,
    base_branch: Option<&str>,
    project_key: Option<&str>,
    workspace_root: &Path,
) -> ExitClass {
    print_repository_branch(&target.label, branch);
    match checks::commit_subject(&target.path, false) {
        Some(subject) => say(format!("Commit: {sha} {subject}")),
        None => say(format!("Commit: {sha}")),
    }
    let previews = push_previews(&target.path, &plan.targets);
    if options.show_commands || options.verbose {
        for preview in &previews {
            say(preview);
        }
    }
    execute_push(
        target,
        branch,
        sha,
        &plan.targets,
        options,
        base_branch,
        project_key,
        workspace_root,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_push(
    target: &Target,
    branch: &str,
    sha: &str,
    targets: &[push::PushTarget],
    options: &Options,
    base_branch: Option<&str>,
    project_key: Option<&str>,
    workspace_root: &Path,
) -> ExitClass {
    let protected = is_protected_branch(branch, base_branch);
    let mut first_failure: Option<u8> = None;
    for push_target in targets {
        say(format!("Push target: {}", push_target.label()));
        let args: Vec<&str> = push_target.args.iter().map(String::as_str).collect();
        let retry = display_command(&target.path, &args);
        if !protected
            && let Err(problem) = attestation::require_publication_attestation(
                &target.path,
                &push_target.remote,
                &target.label,
                branch,
                sha,
                base_branch,
                project_key,
                Some(workspace_root),
                options.without_attestation,
                "Push blocked by policy",
                options.verbose,
            )
        {
            report_problem(&problem);
            say(format!(
                "Push stopped before writing to {}; commit {sha} is kept locally",
                push_target.remote
            ));
            say(format!(
                "Next: resolve the Kontor attestation refusal, or pass --without-attestation deliberately, then retry the push: {retry}"
            ));
            return ExitClass::Unexpected;
        }
        let outcome = push::run_push_target(
            &target.path,
            push_target,
            options.verbose || process::is_terminal(),
        );
        if outcome.success() {
            let combined = outcome.combined();
            if combined.contains("Everything up-to-date") {
                say(format!(
                    "Pushed: {} (already up to date)",
                    push_target.label()
                ));
            } else {
                say(format!("Pushed: {}", push_target.label()));
            }
            continue;
        }
        if outcome.interrupted || checkout::process::interrupted() || outcome.timed_out {
            let state = push::remote_branch_sha(&target.path, &push_target.remote, branch);
            let mut remote_has_commit = false;
            match state {
                Ok(Some(remote_sha)) if remote_sha == sha => {
                    remote_has_commit = true;
                    say(format!(
                        "Remote {} has commit {sha} on refs/heads/{branch}",
                        push_target.remote
                    ));
                }
                Ok(Some(remote_sha)) => {
                    say(format!(
                        "Remote {} does not have local commit {sha}; refs/heads/{branch} is at {remote_sha}",
                        push_target.remote
                    ));
                }
                Ok(None) => {
                    say(format!(
                        "Remote {} does not have refs/heads/{branch}",
                        push_target.remote
                    ));
                }
                Err(problem) => {
                    say(format!(
                        "Could not check remote {}: {problem}",
                        push_target.remote
                    ));
                }
            }
            say(format!("Commit {sha} is kept locally on branch '{branch}'"));
            if remote_has_commit {
                say("Next: the commit is published; nothing more is required");
            } else {
                say(format!("Next: retry the push when ready: {retry}"));
            }
            return ExitClass::Code(if outcome.timed_out { 124 } else { 130 });
        }
        error(format!(
            "Push failed for {} in {}",
            push_target.label(),
            target.label
        ));
        for line in outcome.detail_lines(8) {
            say(format!("  {line}"));
        }
        if push::failed_because_remote_moved(&outcome) {
            say(format!(
                "Push rejected: remote branch '{branch}' on {} moved on",
                push_target.remote
            ));
            match push::remote_branch_sha(&target.path, &push_target.remote, branch) {
                Ok(Some(remote_sha)) => say(format!(
                    "Remote {} has refs/heads/{branch} at {remote_sha}",
                    push_target.remote
                )),
                Ok(None) => say(format!(
                    "Remote {} has no refs/heads/{branch}",
                    push_target.remote
                )),
                Err(problem) => say(format!(
                    "Could not check remote {}: {problem}",
                    push_target.remote
                )),
            }
            say(format!("Commit {sha} is kept locally on branch '{branch}'"));
            let fetch = display_command(&target.path, &["fetch", &push_target.remote]);
            let rebase = display_command(
                &target.path,
                &["rebase", &format!("{}/{}", push_target.remote, branch)],
            );
            say(format!(
                "Next: {fetch} && {rebase}, then push again: {retry}"
            ));
        } else {
            say(format!("Commit {sha} is kept locally on branch '{branch}'"));
            say(format!(
                "Next: fix the push failure above, then push again: {retry}"
            ));
        }
        if first_failure.is_none() {
            first_failure = Some(clamp_code(outcome.code));
        }
    }
    match first_failure {
        Some(code) => ExitClass::Code(code),
        None => ExitClass::Success,
    }
}

pub(super) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    install_interrupt_handler();
    let options = parse_options(git_matches, matches);
    let cwd = match repo::current_dir() {
        Ok(path) => path,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let config_root =
        match crate::selection::selected_config_dir(options.config_dir.as_deref().map(Path::new)) {
            Ok(Some(root)) => root,
            Ok(None) => {
                error(
                    "config folder selection missing: pass --config-dir or set KONTOR_CONFIG_DIR",
                );
                return ExitClass::Local;
            }
            Err(problem) => {
                error(problem);
                return ExitClass::Local;
            }
        };
    let (settings, branch_settings, root, entries, root_alias) =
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
    let rules = match message::load_rules(&config_root) {
        Ok(rules) => rules,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let project_key = branch_settings
        .tracker_project_key
        .clone()
        .or_else(|| settings.project_key.clone());
    let target = match resolve_repository(
        options.repo.as_deref(),
        &cwd,
        &root,
        &entries,
        &root_alias,
        &settings,
    ) {
        Ok(target) => target,
        Err(problem) => {
            report_problem(&problem);
            return ExitClass::Unexpected;
        }
    };
    if let Err(problem) = checks::preflight_repository(&target.path, &target.label, options.verbose)
    {
        if checkout::process::interrupted() {
            return interrupted_before_change();
        }
        report_problem(&problem);
        return ExitClass::Unexpected;
    }
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }
    let branch = match push::current_branch(&target.path, options.verbose) {
        Some(branch) if !branch.is_empty() => branch,
        _ => {
            if checkout::process::interrupted() {
                return interrupted_before_change();
            }
            error(format!(
                "{}: detached HEAD; check out a branch before committing",
                target.label
            ));
            return ExitClass::Unexpected;
        }
    };
    let selection = match checks::selected_changes(
        &target.path,
        options.include_unstaged,
        options.include_untracked,
        options.verbose,
    ) {
        Ok(selection) => selection,
        Err(problem) => {
            if checkout::process::interrupted() {
                return interrupted_before_change();
            }
            error(format!("Cannot inspect {}: {problem}", target.label));
            return ExitClass::Unexpected;
        }
    };
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }
    let mut built_message: Option<String> = None;
    if let Some(raw_message) = options.message.as_deref() {
        match message::validate_subject(raw_message, &rules, project_key.as_deref()) {
            Ok(kind) => {
                if kind == message::SubjectKind::TrackerOnly
                    && !options.force_release
                    && !options.skip_build
                {
                    let (warning, hint) = message::tracker_warning(
                        message::first_line(raw_message),
                        project_key.as_deref(),
                    );
                    warn(warning);
                    say(hint);
                }
            }
            Err(problem) => {
                if checkout::process::interrupted() {
                    return interrupted_before_change();
                }
                error(format!("Invalid commit message: {problem}"));
                return ExitClass::Unexpected;
            }
        }
        let markers = message::Markers {
            skip_jira_key: options.skip_jira_key,
            force_release: options.force_release,
            skip_build: options.skip_build,
            allow_protected_push: options.allow_protected_push,
        };
        built_message = Some(message::build_message(raw_message, &markers, &target.path));
    } else if !selection.chosen.is_empty() {
        error(format!(
            "Changes are selected in {} but no commit message was provided",
            target.label
        ));
        say("Use -m <message> (or --message <message>) for the commit message");
        return ExitClass::Unexpected;
    }
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }
    let push_plan = if options.push {
        if !options.allow_protected_push {
            if is_protected_branch(&branch, settings.base_branch.as_deref()) {
                error(format!(
                    "Push blocked by policy: current branch '{branch}' is protected"
                ));
                say(
                    "Use a feature branch, or pass --allow-protected-push if you are explicitly authorized",
                );
                return ExitClass::Unexpected;
            }
            if let Err(problem) =
                validate_publication_branch(&branch, &branch_settings, project_key.as_deref())
            {
                error(format!(
                    "Push blocked by policy: branch '{branch}' refused ({problem})"
                ));
                for line in branch_policy_hints(&branch_settings, project_key.as_deref()) {
                    say(line);
                }
                return ExitClass::Unexpected;
            }
        }
        let upstream =
            match push::upstream_for_label(&target.path, &target.label, &branch, options.verbose) {
                Ok(upstream) => upstream,
                Err(problem) => {
                    if checkout::process::interrupted() {
                        return interrupted_before_change();
                    }
                    report_problem(&problem);
                    return ExitClass::Unexpected;
                }
            };
        let targets =
            match push::build_push_targets(&target.path, &target.label, &branch, options.verbose) {
                Ok(targets) => targets,
                Err(problem) => {
                    if checkout::process::interrupted() {
                        return interrupted_before_change();
                    }
                    report_problem(&problem);
                    return ExitClass::Unexpected;
                }
            };
        Some(PushPlan { upstream, targets })
    } else {
        None
    };
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }
    let old_head = match checks::head_oid(&target.path, options.verbose) {
        Ok(head) => head,
        Err(problem) => {
            error(format!("Cannot read HEAD in {}: {problem}", target.label));
            return ExitClass::Unexpected;
        }
    };
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }

    if selection.chosen.is_empty() {
        let Some(plan) = push_plan.as_ref() else {
            if selection.any_status {
                error(format!(
                    "No selected changes to commit in {} (default mode uses staged changes only)",
                    target.label
                ));
                say("Use --include-unstaged and/or --include-untracked to widen selection");
            } else {
                error(format!("No changes to commit in {}", target.label));
            }
            return ExitClass::Unexpected;
        };
        let has_commit = old_head.is_some();
        let pending = has_commit && plan.upstream.publication_push_pending();
        if !pending {
            print_repository_branch(&target.label, &branch);
            say("No new changes to commit and nothing pending push");
            return ExitClass::Success;
        }
        if options.dry_run {
            print_repository_branch(&target.label, &branch);
            for preview in push_previews(&target.path, &plan.targets) {
                say(&preview);
            }
            for push_target in &plan.targets {
                say(format!("Push target: {}", push_target.label()));
            }
            say("Dry run complete");
            return ExitClass::Success;
        }
        let sha = old_head.unwrap_or_default();
        return run_push_only(
            &target,
            &branch,
            &sha,
            plan,
            &options,
            settings.base_branch.as_deref(),
            project_key.as_deref(),
            &root,
        );
    }

    let raw_message = options.message.as_deref().unwrap_or("");
    let built = built_message.unwrap_or_else(|| raw_message.to_owned());
    let stage_commands = stage_commands(&selection);
    let commit_command = commit_args(&built);
    let stage_previews: Vec<String> = stage_commands
        .iter()
        .map(|args| preview_os_command(&target.path, args))
        .collect();
    let commit_preview = commit_preview(&target.path, &built);
    let push_previews = push_plan
        .as_ref()
        .map(|plan| push_previews(&target.path, &plan.targets))
        .unwrap_or_default();

    if options.dry_run {
        print_repository_branch(&target.label, &branch);
        print_selected_files(&selection.chosen);
        print_commit_message(&built);
        for preview in stage_previews
            .iter()
            .chain(std::iter::once(&commit_preview))
        {
            say(preview);
        }
        for preview in &push_previews {
            say(preview);
        }
        if let Some(plan) = push_plan.as_ref() {
            for push_target in &plan.targets {
                say(format!("Push target: {}", push_target.label()));
            }
        }
        say("Dry run complete");
        return ExitClass::Success;
    }

    print_repository_branch(&target.label, &branch);
    print_selected_files(&selection.chosen);
    if options.show_commands || options.verbose {
        for preview in stage_previews
            .iter()
            .chain(std::iter::once(&commit_preview))
        {
            say(preview);
        }
        for preview in &push_previews {
            say(preview);
        }
    }

    let backup = match checks::IndexBackup::capture(&target.path, options.verbose) {
        Ok(backup) => backup,
        Err(problem) => {
            error(format!("Cannot prepare {}: {problem}", target.label));
            return ExitClass::Unexpected;
        }
    };
    let mut guard = IndexRestoreGuard {
        backup,
        armed: true,
    };
    let stream = options.verbose || process::is_terminal();
    for args in &stage_commands {
        let refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
        let outcome = process::run(&target.path, &refs, &[], false, stream, None);
        if !outcome.success() {
            error(format!("Staging failed in {}", target.label));
            for line in outcome.detail_lines(8) {
                say(format!("  {line}"));
            }
            return run_failed_commit(&target, &options, guard, outcome, false);
        }
        if checkout::process::interrupted() {
            error("Commit interrupted before commit; no commit was created");
            match restore_index(&mut guard) {
                Ok(()) => say(restore_note(&options)),
                Err(problem) => error(&problem),
            }
            return ExitClass::Code(130);
        }
    }
    if checkout::process::interrupted() {
        error("Commit interrupted before commit; no commit was created");
        match restore_index(&mut guard) {
            Ok(()) => say(restore_note(&options)),
            Err(problem) => error(&problem),
        }
        return ExitClass::Code(130);
    }
    let commit_refs: Vec<&OsStr> = commit_command.iter().map(OsString::as_os_str).collect();
    let outcome = process::run(&target.path, &commit_refs, &[], false, stream, None);
    let new_head = checks::head_oid(&target.path, false).ok().flatten();
    let commit_created = new_head.is_some() && new_head != old_head;
    if !commit_created {
        let interrupted = outcome.interrupted || checkout::process::interrupted();
        return run_failed_commit(&target, &options, guard, outcome, interrupted);
    }
    guard.armed = false;
    let sha = new_head.unwrap_or_default();
    let subject = checks::commit_subject(&target.path, false)
        .unwrap_or_else(|| message::first_line(&built).to_owned());
    say(format!("Commit: {sha} {subject}"));
    print_working_tree(&target.path, &target.label, options.verbose, true);
    if outcome.interrupted || checkout::process::interrupted() {
        error(format!(
            "Commit interrupted after creating commit {sha}; commit kept locally"
        ));
        if let Some(plan) = push_plan.as_ref()
            && let Some(first) = plan.targets.first()
        {
            let args: Vec<&str> = first.args.iter().map(String::as_str).collect();
            say(format!(
                "Next: push when ready: {}",
                display_command(&target.path, &args)
            ));
        } else {
            say("Next: nothing further is required");
        }
        return ExitClass::Code(130);
    }
    if !outcome.success() {
        error(format!(
            "Git reported a failure after commit {sha} in {}",
            target.label
        ));
        for line in outcome.detail_lines(8) {
            say(format!("  {line}"));
        }
        say(format!("Commit {sha} is kept locally on branch '{branch}'"));
        if push_plan.is_some() {
            say("Next: resolve the failure above before pushing");
        }
        return ExitClass::Code(clamp_code(outcome.code));
    }
    if let Some(plan) = push_plan.as_ref() {
        return execute_push(
            &target,
            &branch,
            &sha,
            &plan.targets,
            &options,
            settings.base_branch.as_deref(),
            project_key.as_deref(),
            &root,
        );
    }
    ExitClass::Success
}

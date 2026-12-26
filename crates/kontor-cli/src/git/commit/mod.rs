//! `kontor git commit`: commit exactly the chosen files in one repository and
//! optionally publish the branch to its own remote branch.

mod attestation;
pub(crate) mod auto;
mod checks;
mod flow;
mod merged;
mod message;
mod policy;
mod pr;
mod pr_content;
mod pr_lookup;
mod pr_report;
mod process;
mod publish;
mod pull;
mod push;
mod report;
mod target;
mod title;
mod transition;
mod upstream;

use std::path::Path;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::checkout;
use super::checkout::process::{display_command, install_interrupt_handler};
use super::checkout::selection;

use report::{
    commit_args, commit_preview, failed_commit, interrupted_before_change, print_commit_message,
    print_selected_files, report_extras, report_problem,
};
pub(super) use report::{error, say, warn};
use target::{parse_options, resolve_repository};

pub(super) fn clamp_code(code: i32) -> u8 {
    report::clamp_code(code)
}

pub(super) fn current_branch_for(path: &Path, verbose: bool) -> Option<String> {
    push::current_branch(path, verbose)
}

pub(super) fn resolve_location(
    repo_option: Option<&str>,
    cwd: &Path,
    root: &Path,
    entries: &[super::catalog::RepoEntry],
    root_alias: &str,
    settings: &super::config::Settings,
) -> Result<(String, std::path::PathBuf), String> {
    resolve_repository(repo_option, cwd, root, entries, root_alias, settings)
        .map(|target| (target.label, target.path))
}

pub(super) fn recover_pr_state(repo_slug: &str, selector: &str) -> Option<(String, String)> {
    pr_lookup::recover_pr_state(repo_slug, selector)
}

pub(super) fn policy_branch(
    branch: &str,
    branch_settings: &super::config::BranchSettings,
    project_key: Option<&str>,
) -> Result<(), String> {
    policy::validate_branch(branch, branch_settings, project_key).map(|_| ())
}

pub(super) fn policy_title(
    branch: &str,
    title: &str,
    branch_settings: &super::config::BranchSettings,
    project_key: Option<&str>,
) -> Result<(), String> {
    policy::validate_pr_title_for_branch(branch, title, branch_settings, project_key)
}

pub(super) fn policy_release_title(branch: &str) -> Option<String> {
    policy::release_title_expected(branch)
}

pub(super) fn policy_hints(
    branch_settings: &super::config::BranchSettings,
    project_key: Option<&str>,
) -> Vec<String> {
    policy::branch_hints(branch_settings, project_key)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn attest_merge(
    repo_path: &Path,
    label: &str,
    branch: &str,
    sha: &str,
    base_branch: &str,
    project_key: Option<&str>,
    state_root_override: Option<&str>,
    workspace_root: &Path,
    without_attestation: bool,
    verbose: bool,
    pull_request: u64,
    title: &str,
) -> Result<(), String> {
    attestation::require_publication_attestation(
        repo_path,
        "origin",
        label,
        branch,
        sha,
        Some(base_branch),
        project_key,
        state_root_override,
        Some(workspace_root),
        without_attestation,
        "Merge blocked by policy",
        verbose,
        Some(pull_request),
        Some(title),
    )
}

pub(super) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    install_interrupt_handler();
    let options = parse_options(git_matches, matches);
    if flow::validate_flags(&options).is_err() {
        return ExitClass::Unexpected;
    }
    run_with_options(options)
}

/// `kontor acp` and `kontor acpupr`: the same commit flow with automatic
/// message generation and push always enabled.
pub(super) fn run_acp(matches: &ArgMatches, upr: bool) -> ExitClass {
    install_interrupt_handler();
    let options = target::acp_options(matches, upr);
    if flow::validate_flags(&options).is_err() {
        return ExitClass::Unexpected;
    }
    run_with_options(options)
}

fn run_with_options(options: target::Options) -> ExitClass {
    let cwd = match super::repo::current_dir() {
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
    let token_value = branch_settings
        .commit_message
        .token_env_name()
        .and_then(|name| std::env::var(name).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    super::gitcmd::scrub_secret_env(
        &branch_settings.commit_message.secret_env_names(),
        token_value.as_deref(),
    );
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
    if options.pull
        && let Some(class) = pull::run(&target, &options)
    {
        return class;
    }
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
    let branch_ref = match push::current_branch_ref(&target.path, options.verbose) {
        Some(reference) if !reference.is_empty() => reference,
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
    let branch = branch_ref
        .strip_prefix("refs/heads/")
        .unwrap_or(&branch_ref)
        .to_owned();
    if options.create_pr {
        if settings.base_branch.is_none() {
            error("project.forge.base_branch is missing");
            return ExitClass::Local;
        }
        if let Some(class) = flow::enforce_pr_source_branch(
            &target,
            &branch,
            &branch_settings,
            project_key.as_deref(),
            settings.base_branch.as_deref(),
        ) {
            return class;
        }
    }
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
    let mut manual_message: Option<String> = None;
    if !options.force {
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
            manual_message = Some(raw_message.to_owned());
        } else if !options.auto && !selection.chosen.is_empty() {
            error(format!(
                "Changes are selected in {} but no commit message was provided",
                target.label
            ));
            say("Use -m <message> (or --message <message>) for the commit message");
            return ExitClass::Unexpected;
        }
    }
    if options.create_pr
        && let Some(title) = options.pr_title.as_deref()
        && !title::validate_explicit(&branch, title, &branch_settings, project_key.as_deref())
    {
        return ExitClass::Unexpected;
    }
    if options.force && !selection.chosen.is_empty() {
        warn("Local uncommitted changes are ignored in --force mode; no commit will be created");
    }
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }
    let push_targets = if options.push {
        if !options.allow_protected_push {
            if push::is_protected_branch(&branch, settings.base_branch.as_deref()) {
                error(format!(
                    "Push blocked by policy: current branch '{branch}' is protected"
                ));
                say(
                    "Use a feature branch, or pass --allow-protected-push if you are explicitly authorized",
                );
                return ExitClass::Unexpected;
            }
            if let Err(problem) =
                push::validate_publication_branch(&branch, &branch_settings, project_key.as_deref())
            {
                error(format!(
                    "Push blocked by policy: branch '{branch}' refused ({problem})"
                ));
                for line in push::branch_policy_hints(&branch_settings, project_key.as_deref()) {
                    say(line);
                }
                return ExitClass::Unexpected;
            }
        }
        match push::build_push_targets(&target.path, &target.label, &branch, options.verbose) {
            Ok(targets) => Some(targets),
            Err(problem) => {
                if checkout::process::interrupted() {
                    return interrupted_before_change();
                }
                report_problem(&problem);
                return ExitClass::Unexpected;
            }
        }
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
    let transition_key = match transition::prepare(
        &options,
        &branch,
        &target,
        &branch_settings,
        project_key.as_deref(),
    ) {
        transition::TransitionPlan::None => None,
        transition::TransitionPlan::Apply { key } => Some(key),
        transition::TransitionPlan::Refuse(class) => return class,
    };
    let base_branch = settings.base_branch.as_deref().unwrap_or("");
    let flow = flow::Flow {
        target: &target,
        branch: &branch,
        options: &options,
        branch_settings: &branch_settings,
        project_key: project_key.as_deref(),
        workspace_root: &root,
        base_branch,
        transition_key: transition_key.as_deref(),
    };

    if options.force {
        let Some(sha) = old_head.clone() else {
            error(format!("No changes to commit in {}", target.label));
            return ExitClass::Unexpected;
        };
        let Some(targets) = push_targets.as_ref() else {
            error(format!("No changes to commit in {}", target.label));
            return ExitClass::Unexpected;
        };
        return flow::run_force(&flow, &sha, targets);
    }

    if selection.chosen.is_empty() {
        let Some(targets) = push_targets.as_ref() else {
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
        let Some(sha) = old_head.clone() else {
            error(format!("No changes to commit in {}", target.label));
            return ExitClass::Unexpected;
        };
        if options.dry_run {
            say(format!("Repository: {}", target.label));
            say(format!("Branch: {branch}"));
            for preview in publish::previews(&target.path, targets) {
                say(preview);
            }
            for push_target in targets {
                say(format!("Push target: {}", push_target.label()));
            }
            say("Dry run complete");
            if options.create_pr {
                return flow::after_push(&flow, flow::FlowKind::PushOnly, false, false);
            }
            return ExitClass::Success;
        }
        let class = publish::run_push_only(
            &target,
            &branch,
            &sha,
            targets,
            &options,
            settings.base_branch.as_deref(),
            project_key.as_deref(),
            &root,
        );
        if class == ExitClass::Success && options.create_pr {
            return flow::after_push(&flow, flow::FlowKind::PushOnly, true, false);
        }
        return class;
    }

    let (raw_message, generated_tree) = match manual_message {
        Some(message) => (message, None),
        None => {
            let repo_name = if target.label == root_alias {
                root_alias.clone()
            } else {
                target
                    .label
                    .rsplit('/')
                    .next()
                    .unwrap_or(&target.label)
                    .to_owned()
            };
            let tracker = crate::jira::config::TrackerSettings {
                site: branch_settings.tracker_site.clone(),
                project_key: branch_settings.tracker_project_key.clone(),
            };
            let generated = auto::generate(&auto::Input {
                repo: &target.path,
                repo_name: &repo_name,
                root_alias: &root_alias,
                rules: &rules,
                selection: &selection,
                include_unstaged: options.include_unstaged,
                old_head: old_head.as_deref(),
                settings: &branch_settings.commit_message,
                config_root: &config_root,
                provider: &options.auto_provider,
                print_prompt: options.print_prompt,
                label: &target.label,
                branch: &branch,
                project_key: project_key.as_deref(),
                tracker: &tracker,
            });
            match generated {
                auto::Generated::Interrupted => return interrupted_before_change(),
                auto::Generated::Refused(problem) => {
                    error(problem);
                    return ExitClass::Unexpected;
                }
                auto::Generated::Message(generated) => {
                    if let Err(problem) = message::validate_subject(
                        &generated.message,
                        &rules,
                        project_key.as_deref(),
                    ) {
                        error(format!("Invalid commit message: {problem}"));
                        return ExitClass::Unexpected;
                    }
                    (generated.message, Some(generated.tree))
                }
            }
        }
    };
    let markers = message::Markers {
        skip_jira_key: options.skip_jira_key,
        force_release: options.force_release,
        skip_build: options.skip_build,
        allow_protected_push: options.allow_protected_push,
    };
    let built =
        message::build_message(&raw_message, &markers, &target.path, project_key.as_deref());
    if checkout::process::interrupted() {
        return interrupted_before_change();
    }
    let commit_command = commit_args(&built, options.include_unstaged);
    let commit_preview = commit_preview(&target.path, &built, options.include_unstaged);
    let stage_preview = (!selection.untracked.is_empty()).then(|| {
        display_command(
            &target.path,
            &[
                "--literal-pathspecs",
                "add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
        )
    });
    let push_previews = push_targets
        .as_deref()
        .map(|targets| publish::previews(&target.path, targets))
        .unwrap_or_default();

    if options.dry_run {
        say(format!("Repository: {}", target.label));
        say(format!("Branch: {branch}"));
        print_selected_files(&selection.chosen);
        print_commit_message(&built);
        if let Some(preview) = stage_preview.as_ref() {
            say(preview);
        }
        say(&commit_preview);
        for preview in &push_previews {
            say(preview);
        }
        if let Some(targets) = push_targets.as_deref() {
            for push_target in targets {
                say(format!("Push target: {}", push_target.label()));
            }
        }
        say("Dry run complete");
        if options.create_pr {
            return flow::after_push(&flow, flow::FlowKind::Normal, false, true);
        }
        return ExitClass::Success;
    }

    say(format!("Repository: {}", target.label));
    say(format!("Branch: {branch}"));
    print_selected_files(&selection.chosen);
    print_commit_message(&built);
    if options.show_commands || options.verbose {
        if let Some(preview) = stage_preview.as_ref() {
            say(preview);
        }
        say(&commit_preview);
        for preview in &push_previews {
            say(preview);
        }
    }

    if let Some(expected_tree) = generated_tree.as_deref() {
        match auto::verify_snapshot(
            &target.path,
            &selection,
            options.include_unstaged,
            old_head.as_deref(),
            &branch_ref,
            expected_tree,
        ) {
            Ok(true) => {}
            Ok(false) => {
                error(auto::FILES_CHANGED);
                return ExitClass::Unexpected;
            }
            Err(problem) => {
                error(problem);
                return ExitClass::Unexpected;
            }
        }
    }

    if !selection.untracked.is_empty() {
        let outcome = process::run_input(
            &target.path,
            &[
                "--literal-pathspecs",
                "add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            &checks::nul_paths(&selection.untracked),
        );
        if !outcome.success() {
            error(format!("Staging failed in {}", target.label));
            return failed_commit(
                &target,
                &options,
                outcome,
                checkout::process::interrupted(),
                &selection.untracked,
            );
        }
        if checkout::process::interrupted() {
            return failed_commit(
                &target,
                &options,
                process::Outcome {
                    interrupted: true,
                    ..process::Outcome::default()
                },
                true,
                &selection.untracked,
            );
        }
    }

    let commit_refs: Vec<&str> = commit_command.iter().map(String::as_str).collect();
    let outcome = process::run(&target.path, &commit_refs, &[], false);
    let new_head = checks::head_oid(&target.path, false).ok().flatten();
    let commit_created = new_head.is_some() && new_head != old_head;
    if !commit_created {
        let interrupted = outcome.interrupted || checkout::process::interrupted();
        return failed_commit(
            &target,
            &options,
            outcome,
            interrupted,
            &selection.untracked,
        );
    }
    let sha = new_head.unwrap_or_default();
    let subject = checks::commit_subject(&target.path, false)
        .unwrap_or_else(|| message::first_line(&built).to_owned());
    say(format!("Commit: {sha} {subject}"));
    report_extras(&target.path, old_head.as_deref(), &sha, &selection.chosen);
    if let Ok(count) = checks::remaining_count(&target.path, options.verbose) {
        say(format!(
            "Uncommitted files remaining in {}: {count}",
            target.label
        ));
    }
    if outcome.interrupted || checkout::process::interrupted() {
        error(format!(
            "Commit interrupted after creating commit {sha}; commit kept locally"
        ));
        if let Some(targets) = push_targets.as_deref()
            && let Some(first) = targets.first()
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
        for line in outcome.output.lines() {
            if !line.trim().is_empty() {
                say(format!("  {}", line.trim_end()));
            }
        }
        say(format!("Commit {sha} is kept locally on branch '{branch}'"));
        if push_targets.is_some() {
            say("Next: resolve the failure above before pushing");
        }
        return ExitClass::Code(clamp_code(outcome.code));
    }
    if let Some(targets) = push_targets.as_ref() {
        let class = publish::execute_push(
            &target,
            &branch,
            &sha,
            targets,
            &options,
            settings.base_branch.as_deref(),
            project_key.as_deref(),
            &root,
        );
        if class == ExitClass::Success && options.create_pr {
            return flow::after_push(&flow, flow::FlowKind::Normal, true, true);
        }
        return class;
    }
    ExitClass::Success
}

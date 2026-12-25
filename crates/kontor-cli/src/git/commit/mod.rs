//! `kontor git commit`: commit exactly the chosen files in one repository and
//! optionally publish the branch to its own remote branch.

mod attestation;
mod checks;
mod message;
mod process;
mod publish;
mod push;
mod report;
mod target;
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

pub(super) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    install_interrupt_handler();
    let options = parse_options(git_matches, matches);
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
        built_message = Some(message::build_message(
            raw_message,
            &markers,
            &target.path,
            project_key.as_deref(),
        ));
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
            return ExitClass::Success;
        }
        return publish::run_push_only(
            &target,
            &branch,
            &sha,
            targets,
            &options,
            settings.base_branch.as_deref(),
            project_key.as_deref(),
            &root,
        );
    }

    let raw_message = options.message.as_deref().unwrap_or("");
    let built = built_message.unwrap_or_else(|| raw_message.to_owned());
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
        return ExitClass::Success;
    }

    say(format!("Repository: {}", target.label));
    say(format!("Branch: {branch}"));
    print_selected_files(&selection.chosen);
    if options.show_commands || options.verbose {
        if let Some(preview) = stage_preview.as_ref() {
            say(preview);
        }
        say(&commit_preview);
        for preview in &push_previews {
            say(preview);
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
        return publish::execute_push(
            &target,
            &branch,
            &sha,
            targets,
            &options,
            settings.base_branch.as_deref(),
            project_key.as_deref(),
            &root,
        );
    }
    ExitClass::Success
}

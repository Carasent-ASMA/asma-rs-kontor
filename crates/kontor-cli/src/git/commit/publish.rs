//! Publishing a branch after a commit, or with nothing new to commit.

use std::path::Path;

use crate::output::ExitClass;

use super::super::checkout;
use super::super::checkout::process::display_command;
use super::attestation;
use super::checks;
use super::process::Outcome;
use super::push;
use super::report::{error, say};
use super::target::{Options, Target};

pub(super) fn previews(repo: &Path, targets: &[push::PushTarget]) -> Vec<String> {
    targets
        .iter()
        .map(|target| {
            let args: Vec<&str> = target.args.iter().map(String::as_str).collect();
            display_command(repo, &args)
        })
        .collect()
}

fn interrupted_push(
    target: &Target,
    push_target: &push::PushTarget,
    branch: &str,
    sha: &str,
    retry: &str,
    exit_code: u8,
) -> ExitClass {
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
    ExitClass::Code(exit_code)
}

fn interrupted_before_push(
    push_target: &push::PushTarget,
    branch: &str,
    sha: &str,
    retry: &str,
) -> ExitClass {
    error(format!(
        "Push of {} interrupted before writing to {}",
        push_target.label(),
        push_target.remote
    ));
    say(format!("Commit {sha} is kept locally on branch '{branch}'"));
    say(format!("Next: retry the push when ready: {retry}"));
    ExitClass::Code(130)
}

fn print_output(outcome: &Outcome) {
    for line in outcome.output.lines() {
        if !line.trim().is_empty() {
            say(format!("  {}", line.trim_end()));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_push_only(
    target: &Target,
    branch: &str,
    sha: &str,
    targets: &[push::PushTarget],
    options: &Options,
    base_branch: Option<&str>,
    project_key: Option<&str>,
    workspace_root: &Path,
) -> ExitClass {
    say(format!("Repository: {}", target.label));
    say(format!("Branch: {branch}"));
    match checks::commit_subject(&target.path, false) {
        Some(subject) => say(format!("Commit: {sha} {subject}")),
        None => say(format!("Commit: {sha}")),
    }
    if options.show_commands || options.verbose {
        for preview in previews(&target.path, targets) {
            say(preview);
        }
    }
    execute_push(
        target,
        branch,
        sha,
        targets,
        options,
        base_branch,
        project_key,
        workspace_root,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_push(
    target: &Target,
    branch: &str,
    sha: &str,
    targets: &[push::PushTarget],
    options: &Options,
    base_branch: Option<&str>,
    project_key: Option<&str>,
    workspace_root: &Path,
) -> ExitClass {
    let protected = push::is_protected_branch(branch, base_branch);
    let mut first_failure: Option<u8> = None;
    for push_target in targets {
        say(format!("Push target: {}", push_target.label()));
        let args: Vec<&str> = push_target.args.iter().map(String::as_str).collect();
        let retry = display_command(&target.path, &args);
        if checkout::process::interrupted() {
            return interrupted_before_push(push_target, branch, sha, &retry);
        }
        if !protected
            && let Err(problem) = attestation::require_publication_attestation(
                &target.path,
                &push_target.remote,
                &target.label,
                branch,
                sha,
                base_branch,
                project_key,
                options.state_root.as_deref(),
                Some(workspace_root),
                options.without_attestation,
                "Push blocked by policy",
                options.verbose,
                None,
                None,
            )
        {
            for line in problem.lines() {
                error(line);
            }
            say(format!(
                "Push stopped before writing to {}; commit {sha} is kept locally",
                push_target.remote
            ));
            say(format!(
                "Next: resolve the Kontor attestation refusal, or pass --without-attestation deliberately, then retry the push: {retry}"
            ));
            return ExitClass::Unexpected;
        }
        // A signal can arrive while Kontor decides the attestation; do not
        // start Git afterwards.
        if checkout::process::interrupted() {
            return interrupted_before_push(push_target, branch, sha, &retry);
        }
        let outcome = push::run_push_target(&target.path, push_target);
        if outcome.success() {
            for line in outcome.output.lines() {
                if !line.trim().is_empty() {
                    say(line.trim_end());
                }
            }
            say(format!("Pushed: {}", push_target.label()));
            continue;
        }
        if outcome.interrupted || checkout::process::interrupted() || outcome.timed_out {
            return interrupted_push(
                target,
                push_target,
                branch,
                sha,
                &retry,
                if outcome.timed_out { 124 } else { 130 },
            );
        }
        error(format!(
            "Push failed for {} in {}",
            push_target.label(),
            target.label
        ));
        print_output(&outcome);
        if let Some(remote_sha) =
            push::remote_moved_on(&target.path, &push_target.remote, branch, sha)
        {
            say(format!(
                "Push rejected: remote branch '{branch}' on {} moved on",
                push_target.remote
            ));
            say(format!(
                "Remote {} has refs/heads/{branch} at {remote_sha}",
                push_target.remote
            ));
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
            first_failure = Some(super::clamp_code(outcome.code));
        }
    }
    match first_failure {
        Some(code) => ExitClass::Code(code),
        None => ExitClass::Success,
    }
}

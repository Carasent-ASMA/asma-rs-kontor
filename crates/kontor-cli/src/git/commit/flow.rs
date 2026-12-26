//! Commit flow flag validation, early PR branch policy and post-push flow
//! orchestration for pull requests and Jira transitions.

use std::path::Path;

use crate::output::ExitClass;

use super::super::config::BranchSettings;
use super::super::gh;
use super::policy;
use super::pr::{self, PrStep};
use super::publish;
use super::push;
use super::report::{error, say, warn};
use super::target::{Options, Target};
use super::transition;

fn usage_error(message: &str, hint: &str) -> Result<(), ()> {
    error(message);
    say(hint);
    Err(())
}

/// Refuse flag combinations before touching the repository or Jira.
pub(super) fn validate_flags(options: &Options) -> Result<(), ()> {
    if options.auto && options.message.is_some() {
        return usage_error(
            "--auto cannot be combined with --message",
            "Use either -m <message> or --auto",
        );
    }
    if options.create_pr && !options.push {
        return usage_error(
            "--create-pr is only available together with --push",
            "Use: kontor git commit <target> ... --push --create-pr",
        );
    }
    if options
        .transition
        .as_deref()
        .is_some_and(|query| !query.is_empty())
        && !options.create_pr
    {
        return usage_error(
            "--transition requires --create-pr",
            "Use: kontor git commit <target> ... --push --create-pr --transition \"DEV COMPLETE\"",
        );
    }
    if options.force && !options.create_pr {
        return usage_error(
            "--force requires --create-pr",
            "Use: kontor git commit <target> ... --push --create-pr --force",
        );
    }
    if options.draft && !options.create_pr {
        return usage_error(
            "--draft requires --create-pr",
            "Use: kontor git commit <target> ... --push --create-pr --draft",
        );
    }
    if options.pr_title.is_some() && !options.create_pr {
        return usage_error(
            "--pr-title requires --create-pr",
            "Use: kontor git commit <target> ... --push --create-pr --pr-title \"<title>\"",
        );
    }
    if options.pr_body.is_some() && !options.create_pr {
        return usage_error(
            "--pr-body requires --create-pr",
            "Use: kontor git commit <target> ... --push --create-pr --pr-body \"<body>\"",
        );
    }
    Ok(())
}

/// Refuse a protected or malformed PR source branch before any local change.
pub(super) fn enforce_pr_source_branch(
    target: &Target,
    branch: &str,
    branch_settings: &BranchSettings,
    project_key: Option<&str>,
    base_branch: Option<&str>,
) -> Option<ExitClass> {
    if policy::is_protected(branch, base_branch) {
        error(format!(
            "PR flow blocked for {}: current branch '{}' is protected",
            target.label,
            gh::safe_text(branch)
        ));
        warn(format!(
            "Creating PR from protected branches is not allowed for {}",
            target.label
        ));
        say(format!(
            "Create/switch the target repo to a Jira feature branch and retry (for example: {})",
            policy::example_branch_name(branch_settings, project_key, 1234)
        ));
        return Some(ExitClass::Unexpected);
    }
    if let Err(problem) = policy::validate_branch(branch, branch_settings, project_key) {
        error(format!(
            "PR flow blocked for {}: branch '{}' refused ({problem})",
            target.label,
            gh::safe_text(branch)
        ));
        for line in policy::branch_hints(branch_settings, project_key) {
            say(line);
        }
        return Some(ExitClass::Unexpected);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FlowKind {
    Normal,
    PushOnly,
    Force,
}

pub(super) struct Flow<'a> {
    pub target: &'a Target,
    pub branch: &'a str,
    pub options: &'a Options,
    pub branch_settings: &'a BranchSettings,
    pub project_key: Option<&'a str>,
    pub workspace_root: &'a Path,
    pub base_branch: &'a str,
    pub transition_key: Option<&'a str>,
}

fn exit_class(code: u8) -> ExitClass {
    if code == 0 {
        ExitClass::Success
    } else {
        ExitClass::Code(code)
    }
}

fn success_line(flow: &Flow<'_>, kind: FlowKind) {
    match kind {
        FlowKind::Normal => say(format!("Commit flow complete for {}", flow.target.label)),
        FlowKind::PushOnly => {
            say(format!("PR flow complete for {}", flow.target.label));
            say("Push-only flow complete");
        }
        FlowKind::Force => say(format!("Force PR flow complete for {}", flow.target.label)),
    }
}

fn done_line(flow: &Flow<'_>, kind: FlowKind) -> String {
    let done = match kind {
        FlowKind::Normal => "Commit and push already completed",
        FlowKind::PushOnly => "Push already completed",
        FlowKind::Force => "Force push already completed",
    };
    format!("{done} for {}", flow.target.label)
}

fn transition_requested(flow: &Flow<'_>) -> bool {
    flow.options
        .transition
        .as_deref()
        .is_some_and(|query| !query.is_empty())
}

fn report_not_applied(flow: &Flow<'_>) {
    if transition_requested(flow) {
        say("Jira transition not applied because the pull request was not confirmed open");
    }
}

fn report_interrupted(flow: &Flow<'_>, kind: FlowKind) -> ExitClass {
    if flow.options.dry_run {
        error("Dry run interrupted before any change");
        return ExitClass::Code(130);
    }
    error(format!(
        "{}; PR step interrupted before a pull request state was confirmed",
        done_line(flow, kind)
    ));
    report_not_applied(flow);
    ExitClass::Code(130)
}

/// Run the PR step after a push (or in a dry run) and apply `--transition`
/// only when the pull request of this branch is proven open.
pub(super) fn after_push(
    flow: &Flow<'_>,
    kind: FlowKind,
    pushed: bool,
    new_commit_planned: bool,
) -> ExitClass {
    let context = pr::PrContext {
        target: flow.target,
        branch: flow.branch,
        base_branch: flow.base_branch,
        branch_settings: flow.branch_settings,
        project_key: flow.project_key,
        workspace_root: flow.workspace_root,
        options: flow.options,
    };
    let step = pr::create_or_reuse(&context, pushed, new_commit_planned);
    match step {
        PrStep::Open => {
            if let Some(key) = flow.transition_key {
                let class = transition::apply(key, flow.options);
                if class != ExitClass::Success {
                    return class;
                }
            }
            success_line(flow, kind);
            ExitClass::Success
        }
        PrStep::Stop { code, merged } => {
            if merged {
                return exit_class(code);
            }
            if !flow.options.dry_run {
                if code == 0 {
                    success_line(flow, kind);
                } else {
                    say(format!(
                        "{}; no pull request was confirmed open",
                        done_line(flow, kind)
                    ));
                    say("No pull request was created and no status change was applied");
                }
            } else if code == 0 {
                success_line(flow, kind);
            } else {
                say("Dry run: no pull request was confirmed and no status change was applied");
            }
            if !(code == 0 && flow.options.dry_run) {
                report_not_applied(flow);
            }
            exit_class(code)
        }
        PrStep::Interrupted => report_interrupted(flow, kind),
        PrStep::TimedOut => report_timed_out(flow, kind),
    }
}

fn report_timed_out(flow: &Flow<'_>, kind: FlowKind) -> ExitClass {
    if flow.options.dry_run {
        error("Dry run timed out before any change");
        return ExitClass::Code(124);
    }
    error(format!("{}; PR step timed out", done_line(flow, kind)));
    report_not_applied(flow);
    ExitClass::Code(124)
}

/// Push without creating a commit and then open or reuse the PR.
pub(super) fn run_force(flow: &Flow<'_>, sha: &str, targets: &[push::PushTarget]) -> ExitClass {
    let options = flow.options;
    say(format!("Repository: {}", flow.target.label));
    say(format!("Branch: {}", flow.branch));
    if options.show_commands || options.verbose || options.dry_run {
        for preview in publish::previews(&flow.target.path, targets) {
            say(preview);
        }
    }
    if options.dry_run {
        for target in targets {
            say(format!("Push target: {}", target.label()));
        }
        say("Dry run complete");
        return after_push(flow, FlowKind::Force, false, false);
    }
    let class = publish::execute_push(
        flow.target,
        flow.branch,
        sha,
        targets,
        options,
        Some(flow.base_branch),
        flow.project_key,
        flow.workspace_root,
    );
    if class != ExitClass::Success {
        return class;
    }
    after_push(flow, FlowKind::Force, true, false)
}

//! Open, reuse or stop at the pull request of a published branch.

use std::path::Path;

use super::super::checkout::process as runner;
use super::super::config::BranchSettings;
use super::super::gh::{self, GH_TIMEOUT, GhCall};
use super::attestation;
use super::checks;
use super::merged::{self, LookupError, MergedPr};
use super::policy;
use super::pr_content;
use super::pr_lookup::{self, ExistingLookup, RecoveredState};
use super::pr_report::{report_create_failure, report_unknown_state};
use super::report::{clamp_code, error, say, warn};
use super::target::{Options, Target};
use super::title;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PrStep {
    Open,
    Stop { code: u8, merged: bool },
    Interrupted,
    TimedOut,
}

pub(super) struct PrContext<'a> {
    pub(super) target: &'a Target,
    pub(super) branch: &'a str,
    pub(super) base_branch: &'a str,
    pub(super) branch_settings: &'a BranchSettings,
    pub(super) project_key: Option<&'a str>,
    pub(super) workspace_root: &'a Path,
    pub(super) options: &'a Options,
}

fn pr_attestation(
    ctx: &PrContext<'_>,
    sha: &str,
    blocked: &str,
    pull_request: Option<u64>,
    title: Option<&str>,
) -> bool {
    match attestation::require_publication_attestation(
        &ctx.target.path,
        "origin",
        &ctx.target.label,
        ctx.branch,
        sha,
        Some(ctx.base_branch),
        ctx.project_key,
        ctx.options.state_root.as_deref(),
        Some(ctx.workspace_root),
        ctx.options.without_attestation,
        blocked,
        ctx.options.verbose,
        pull_request,
        title,
    ) {
        Ok(()) => true,
        Err(problem) => {
            for line in problem.lines() {
                error(line);
            }
            false
        }
    }
}

fn head_sha(target: &Target) -> Result<String, ()> {
    match checks::head_oid(&target.path, false) {
        Ok(Some(sha)) => Ok(sha),
        Ok(None) => {
            error("the repository has no HEAD to attest");
            Err(())
        }
        Err(problem) => {
            error(format!("Cannot read HEAD in {}: {problem}", target.label));
            Err(())
        }
    }
}

fn reuse_existing(ctx: &PrContext<'_>, existing: pr_lookup::ExistingPr) -> PrStep {
    if let Err(problem) = policy::validate_pr_title_for_branch(
        ctx.branch,
        &existing.title,
        ctx.branch_settings,
        ctx.project_key,
    ) {
        error(format!(
            "PR reuse blocked by policy: existing title refused ({problem})"
        ));
        let expected = policy::release_title_expected(ctx.branch).unwrap_or_else(|| {
            format!(
                "{}-<number> <description>",
                ctx.project_key.unwrap_or("KEY")
            )
        });
        say(format!(
            "Fix it first: gh pr edit {} --title '{expected}'",
            gh::safe_text(&existing.url)
        ));
        return PrStep::Stop {
            code: 1,
            merged: false,
        };
    }
    if !ctx.options.dry_run {
        let Ok(sha) = head_sha(ctx.target) else {
            return PrStep::Stop {
                code: 1,
                merged: false,
            };
        };
        if !pr_attestation(
            ctx,
            &sha,
            "PR reuse blocked by policy",
            existing.number,
            Some(&existing.title),
        ) {
            return PrStep::Stop {
                code: 1,
                merged: false,
            };
        }
    }
    say(format!(
        "GitHub PR already exists: {}",
        gh::safe_text(&existing.url)
    ));
    PrStep::Open
}

fn recovered_outcome(
    ctx: &PrContext<'_>,
    repo_slug: &str,
    pushed: bool,
    output: Option<&gh::GhOutput>,
    state: RecoveredState,
) -> PrStep {
    match state {
        RecoveredState::Open(url) => {
            say(format!("Pull request is open: {}", gh::safe_text(&url)));
            PrStep::Open
        }
        RecoveredState::Merged(url) => {
            let merged = MergedPr {
                url,
                number: None,
                head_oid: String::new(),
            };
            merged::report_merged_pr(&merged, ctx.branch, pushed, ctx.options.dry_run);
            let code = merged::merged_stop_code(&[merged], ctx.options.transition.as_deref());
            PrStep::Stop { code, merged: true }
        }
        RecoveredState::Unknown => {
            if let Some(output) = output {
                report_create_failure(ctx.target, repo_slug, output);
            } else {
                warn("No PRs were created after push");
            }
            report_unknown_state(repo_slug, ctx.branch, ctx.base_branch);
            if output.is_some_and(|output| output.timed_out) {
                PrStep::TimedOut
            } else {
                PrStep::Stop {
                    code: output.map_or(1, |output| clamp_code(output.code)),
                    merged: false,
                }
            }
        }
    }
}

fn create_failure(
    ctx: &PrContext<'_>,
    repo_slug: &str,
    pushed: bool,
    output: &gh::GhOutput,
) -> PrStep {
    let user_interrupted = output.interrupted || runner::interrupted();
    if user_interrupted {
        report_unknown_state(repo_slug, ctx.branch, ctx.base_branch);
        return PrStep::Interrupted;
    }
    let state = pr_lookup::recover_state(&ctx.target.path, repo_slug, ctx.branch, ctx.base_branch);
    recovered_outcome(ctx, repo_slug, pushed, Some(output), state)
}

fn create_pr(
    ctx: &PrContext<'_>,
    repo_slug: &str,
    resolved_title: &str,
    resolved_body: &str,
    pushed: bool,
) -> PrStep {
    let branch = ctx.branch;
    let base_branch = ctx.base_branch;
    let mut arguments: Vec<String> = [
        "pr",
        "create",
        "--repo",
        repo_slug,
        "--head",
        branch,
        "--base",
        base_branch,
        "--title",
        resolved_title,
        "--body",
        resolved_body,
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect();
    if ctx.options.draft {
        arguments.push("--draft".to_owned());
    }
    say(gh::format_command(&arguments));
    match gh::call_gh(&arguments, GH_TIMEOUT, false) {
        GhCall::Missing => {
            error("GitHub CLI not found in PATH");
            say("Install: https://cli.github.com/");
            PrStep::Stop {
                code: 1,
                merged: false,
            }
        }
        GhCall::Interrupted => {
            report_unknown_state(repo_slug, branch, base_branch);
            PrStep::Interrupted
        }
        GhCall::Output(output) => {
            if output.success() {
                let url = output.stdout.trim();
                if url.is_empty() {
                    let state =
                        pr_lookup::recover_state(&ctx.target.path, repo_slug, branch, base_branch);
                    return recovered_outcome(ctx, repo_slug, pushed, None, state);
                }
                say(format!("Created GitHub PR: {}", gh::safe_text(url)));
                return PrStep::Open;
            }
            create_failure(ctx, repo_slug, pushed, &output)
        }
    }
}

pub(super) fn create_or_reuse(
    ctx: &PrContext<'_>,
    pushed: bool,
    new_commit_planned: bool,
) -> PrStep {
    let target = ctx.target;
    let branch = ctx.branch;
    let base_branch = ctx.base_branch;
    let options = ctx.options;
    let repo_slug = match gh::resolve_github_repo(&target.path) {
        Ok(slug) => slug,
        Err(problem) => {
            warn(gh::slug_warning(&target.path, problem));
            if !options.dry_run {
                warn("No PRs were created after push");
            }
            return PrStep::Stop {
                code: 1,
                merged: false,
            };
        }
    };
    let subjects = if options.pr_title.is_none() || options.pr_body.is_none() {
        pr_content::branch_commit_subjects(&target.path, base_branch)
    } else {
        Vec::new()
    };
    let resolved_title = match title::resolve(
        branch,
        options,
        ctx.branch_settings,
        ctx.project_key,
        &subjects,
    ) {
        Ok(title) => title,
        Err(()) => {
            return PrStep::Stop {
                code: 1,
                merged: false,
            };
        }
    };
    let resolved_body = options
        .pr_body
        .clone()
        .unwrap_or_else(|| pr_content::build_pr_body(&subjects));

    match pr_lookup::find_existing_pr(&repo_slug, branch, base_branch, false) {
        ExistingLookup::Interrupted => return PrStep::Interrupted,
        ExistingLookup::TimedOut => {
            error("GitHub PR lookup timed out; no pull request state was confirmed");
            return PrStep::TimedOut;
        }
        ExistingLookup::Found(existing) => {
            return reuse_existing(ctx, existing);
        }
        ExistingLookup::None => {}
    }

    if !(options.dry_run && new_commit_planned) {
        match merged::find_merged_pr_covering_head(
            &target.path,
            &repo_slug,
            branch,
            base_branch,
            options.dry_run,
        ) {
            Err(LookupError::Interrupted) => return PrStep::Interrupted,
            Err(LookupError::TimedOut) => {
                error(
                    "Cannot tell whether this branch is already merged; the GitHub CLI timed out",
                );
                say("No pull request was created and no Jira transition was applied");
                return PrStep::TimedOut;
            }
            Err(LookupError::Failure(reason)) => {
                error("Cannot tell whether this branch is already merged; refusing to continue");
                say(format!("Reason: {}", gh::safe_text(&reason)));
                say("No pull request was created and no Jira transition was applied");
                return PrStep::Stop {
                    code: 1,
                    merged: false,
                };
            }
            Ok(Some(merged)) => {
                merged::report_merged_pr(&merged, branch, pushed, options.dry_run);
                let code = merged::merged_stop_code(&[merged], options.transition.as_deref());
                return PrStep::Stop { code, merged: true };
            }
            Ok(None) => {}
        }
    }

    if options.dry_run {
        say(format!("PR target: {repo_slug}"));
        say(format!("Source branch: {branch}"));
        say(format!("Destination branch: {base_branch}"));
        say(format!("Title: {}", gh::safe_text(&resolved_title)));
        if options.draft {
            say("Draft: yes");
        }
        return PrStep::Open;
    }

    let Ok(sha) = head_sha(target) else {
        return PrStep::Stop {
            code: 1,
            merged: false,
        };
    };
    if !pr_attestation(
        ctx,
        &sha,
        "PR creation blocked by policy",
        None,
        Some(&resolved_title),
    ) {
        return PrStep::Stop {
            code: 1,
            merged: false,
        };
    }
    if gh::find_gh().is_none() {
        error("GitHub CLI not found in PATH");
        say("Install: https://cli.github.com/");
        return PrStep::Stop {
            code: 1,
            merged: false,
        };
    }
    create_pr(ctx, &repo_slug, &resolved_title, &resolved_body, pushed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn cleared_up_lost_create_answer_is_open_also_after_timeout() {
        let target = Target {
            label: "shared/one".to_owned(),
            path: PathBuf::from("."),
        };
        let branch_settings = BranchSettings {
            tracker_site: None,
            tracker_project_key: Some("EXM".to_owned()),
            branch_types: None,
            branch_display_order: None,
            branch_rules: None,
            commit_message: Default::default(),
        };
        let options = Options::default();
        let context = PrContext {
            target: &target,
            branch: "feat/EXM-20-timeout",
            base_branch: "master",
            branch_settings: &branch_settings,
            project_key: Some("EXM"),
            workspace_root: Path::new("."),
            options: &options,
        };
        let output = gh::GhOutput {
            code: 124,
            timed_out: true,
            ..Default::default()
        };
        let step = recovered_outcome(
            &context,
            "example/one",
            true,
            Some(&output),
            RecoveredState::Open("https://github.com/example/one/pull/100".to_owned()),
        );
        assert_eq!(step, PrStep::Open);
    }
}

//! `kontor git merge-pr`: squash-merge one attested pull request bound to its
//! judged head commit, or refuse before GitHub is asked.

use std::path::Path;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::checkout::process as runner;
use super::commit;
use super::gh::{self, GH_TIMEOUT, GhCall};
use super::merge_facts::{
    PolicyContext, PullRequestFacts, parse_facts, require_mergeable_facts, short_sha,
};
use super::repo;

struct Options {
    pr_number: Option<i64>,
    match_head: Option<String>,
    delete_branch: bool,
    without_attestation: bool,
    dry_run: bool,
    repo: Option<String>,
    config_dir: Option<String>,
    project_root: Option<String>,
    state_root: Option<String>,
}

fn fleet_publication(
    facts: &PullRequestFacts,
    config: &Path,
    repository: &str,
    source: &Path,
) -> bool {
    let mut command = std::process::Command::new("kontor-fleet");
    command.env("KONTOR_CONFIG_DIR", config);
    command.args([
        "goal",
        "publication",
        "--title",
        &facts.title,
        "--revision",
        &facts.head_sha,
        "--repository",
        repository,
        "--source",
    ]);
    command.arg(source);
    let result = runner::run_program(command, std::time::Duration::from_secs(45), false);
    let answer = serde_json::from_str::<serde_json::Value>(&result.stdout).unwrap_or_default();
    if result.success()
        && !result.timed_out
        && matches!(answer["status"].as_str(), Some("verified" | "unmanaged"))
        && answer["revision"].as_str() == Some(facts.head_sha.as_str())
        && answer["repository"].as_str() == Some(repository)
        && answer["destination"].is_null()
    {
        return true;
    }
    let reason = answer["action"]
        .as_str()
        .unwrap_or("Check the installed Kontor Fleet and the independent review receipts.");
    commit::error(format!("Fleet held the merge. {}", gh::safe_text(reason)));
    false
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

fn parse_options(git_matches: &ArgMatches, matches: &ArgMatches) -> Options {
    Options {
        pr_number: matches.try_get_one::<i64>("pr").ok().flatten().copied(),
        match_head: option(matches, "match_head"),
        delete_branch: matches.get_flag("delete_branch"),
        without_attestation: matches.get_flag("without_attestation"),
        dry_run: matches.get_flag("dry_run"),
        repo: repo_option(git_matches, matches),
        config_dir: option(matches, "config_dir"),
        project_root: option(matches, "project_root"),
        state_root: option(matches, "state_root")
            .or_else(|| option(git_matches, "state_root"))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    }
}

fn read_pull_request(repo_slug: &str, selector: &str) -> Result<PullRequestFacts, ExitClass> {
    let arguments: Vec<String> = [
        "pr",
        "view",
        selector,
        "--repo",
        repo_slug,
        "--json",
        gh::PR_VIEW_FIELDS,
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect();
    let output = match gh::call_gh(&arguments, GH_TIMEOUT, false) {
        GhCall::Missing => {
            commit::error("GitHub CLI not found in PATH");
            commit::say("Install: https://cli.github.com/");
            return Err(ExitClass::Unexpected);
        }
        GhCall::Interrupted => {
            commit::error("Merge interrupted before any change");
            return Err(ExitClass::Code(130));
        }
        GhCall::Output(output) => output,
    };
    if output.interrupted || runner::interrupted() {
        commit::error("Merge interrupted before any change");
        return Err(ExitClass::Code(130));
    }
    if output.timed_out {
        commit::error(format!(
            "Cannot read pull request '{}' in {}",
            gh::safe_text(selector),
            gh::safe_text(repo_slug)
        ));
        commit::say("Reason: the GitHub CLI timed out");
        return Err(ExitClass::Code(124));
    }
    if output.code != 0 {
        commit::error(format!(
            "Cannot read pull request '{}' in {}",
            gh::safe_text(selector),
            gh::safe_text(repo_slug)
        ));
        let detail = output.detail();
        if !detail.is_empty() {
            commit::say(detail);
        }
        return Err(ExitClass::Unexpected);
    }
    parse_facts(&output.stdout).ok_or_else(|| {
        commit::error("GitHub returned an unreadable pull request");
        ExitClass::Unexpected
    })
}

fn report_merge_failure(
    facts: &PullRequestFacts,
    repo_slug: &str,
    selector: &str,
    output: &gh::GhOutput,
    recovered: Option<(String, String)>,
) -> ExitClass {
    let failure_code = if output.timed_out {
        ExitClass::Code(124)
    } else {
        ExitClass::Code(commit::clamp_code(output.code))
    };
    let report_error = || {
        if output.timed_out {
            commit::error(format!("GitHub merge timed out for PR #{}", facts.number));
        } else {
            commit::error(format!("GitHub refused to merge PR #{}", facts.number));
        }
        let detail = output.detail();
        if !detail.is_empty() {
            commit::say(detail);
        }
        commit::say(
            "If the head moved, re-run: the merge is bound to the judged commit on purpose",
        );
    };
    if let Some((state, url)) = recovered.as_ref() {
        let url = gh::safe_text(url);
        if state.eq_ignore_ascii_case("MERGED") {
            commit::say(format!("Pull request is merged: {url}"));
            return ExitClass::Success;
        }
        if state.eq_ignore_ascii_case("OPEN") {
            report_error();
            commit::say(format!("Pull request is open: {url}"));
            return failure_code;
        }
        if state.eq_ignore_ascii_case("CLOSED") {
            report_error();
            commit::say(format!("Pull request is closed: {url}"));
            return failure_code;
        }
    }
    report_error();
    commit::say(format!(
        "Pull request state is unknown for PR #{} ({}); check: gh pr view {} --repo {} --json state,url",
        facts.number,
        gh::safe_text(&facts.url),
        gh::safe_text(selector),
        gh::safe_text(repo_slug)
    ));
    failure_code
}

fn require_slug(path: &Path) -> Result<String, ExitClass> {
    match gh::resolve_github_repo(path) {
        Ok(slug) => Ok(slug),
        Err(problem) => {
            commit::warn(gh::slug_warning(path, problem));
            commit::error(format!(
                "Merge blocked: the remote of {} is not a GitHub repository",
                path.display()
            ));
            Err(ExitClass::Unexpected)
        }
    }
}

pub(super) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    runner::install_interrupt_handler();
    let options = parse_options(git_matches, matches);
    let cwd = match repo::current_dir() {
        Ok(path) => path,
        Err(problem) => {
            commit::error(problem);
            return ExitClass::Local;
        }
    };
    let selected =
        match crate::selection::selected_config(options.config_dir.as_deref().map(Path::new)) {
            Ok(selected) => selected,
            Err(problem) => {
                commit::error(problem);
                return ExitClass::Local;
            }
        };
    let (settings, branch_settings, root, entries, root_alias) =
        match super::checkout::selection::load_branch_workspace_from(
            &selected,
            options.project_root.as_deref(),
            &cwd,
            super::WorkspaceChange::Change(options.repo.as_deref()),
        ) {
            Ok(loaded) => loaded,
            Err(problem) => {
                commit::error(problem);
                return ExitClass::Local;
            }
        };
    let (label, path) = match commit::resolve_location(
        options.repo.as_deref(),
        &cwd,
        &root,
        &entries,
        &root_alias,
        &settings,
    ) {
        Ok(location) => location,
        Err(problem) => {
            for line in problem.lines() {
                commit::error(line);
            }
            return ExitClass::Unexpected;
        }
    };
    let base_branch = match settings.base_branch.as_deref() {
        Some(branch) => branch,
        None => {
            commit::error("project.forge.base_branch is missing");
            return ExitClass::Local;
        }
    };
    let repo_slug = match require_slug(&path) {
        Ok(slug) => slug,
        Err(class) => return class,
    };
    let selector = match options.pr_number {
        Some(number) => number.to_string(),
        None => match commit::current_branch_for(&path, false) {
            Some(branch) if !branch.is_empty() => branch,
            _ => {
                commit::error("Merge blocked: pass --pr <number> or check out the branch to merge");
                return ExitClass::Unexpected;
            }
        },
    };
    if gh::find_gh().is_none() {
        commit::error("GitHub CLI not found in PATH");
        commit::say("Install: https://cli.github.com/");
        return ExitClass::Unexpected;
    }
    let facts = match read_pull_request(&repo_slug, &selector) {
        Ok(facts) => facts,
        Err(class) => return class,
    };
    if let Some(expected) = options.match_head.as_deref()
        && facts.head_sha != expected
    {
        let actual = short_sha(&facts.head_sha);
        let actual = if actual.is_empty() {
            "unknown".to_owned()
        } else {
            actual
        };
        commit::error(format!(
            "Merge blocked: PR #{} is at head {actual}, not the checked head {}; check it again",
            facts.number,
            short_sha(expected)
        ));
        return ExitClass::Unexpected;
    }
    let project_key = branch_settings
        .tracker_project_key
        .clone()
        .or_else(|| settings.project_key.clone());
    let policy = PolicyContext {
        base_branch,
        branch_settings: &branch_settings,
        project_key: project_key.as_deref(),
    };
    if let Some(class) = require_mergeable_facts(&facts, &policy) {
        return class;
    }
    if runner::interrupted() {
        commit::error("Merge interrupted before any change");
        return ExitClass::Code(130);
    }
    if !options.dry_run
        && let Err(problem) = commit::attest_merge(
            &path,
            &label,
            &facts.head_ref,
            &facts.head_sha,
            base_branch,
            project_key.as_deref(),
            options.state_root.as_deref(),
            &root,
            options.without_attestation,
            false,
            u64::try_from(facts.number).unwrap_or(0),
            &facts.title,
        )
    {
        for line in problem.lines() {
            commit::error(line);
        }
        return ExitClass::Unexpected;
    }
    let mut arguments: Vec<String> = vec![
        "pr".to_owned(),
        "merge".to_owned(),
        facts.number.to_string(),
        "--repo".to_owned(),
        repo_slug.clone(),
        "--squash".to_owned(),
        "--match-head-commit".to_owned(),
        facts.head_sha.clone(),
    ];
    if options.delete_branch {
        arguments.push("--delete-branch".to_owned());
    }
    commit::say(gh::format_command(&arguments));
    if options.dry_run {
        commit::say(format!(
            "Dry run: PR #{} ({}) would be squash-merged at {}",
            facts.number,
            gh::safe_text(&facts.title),
            short_sha(&facts.head_sha)
        ));
        commit::say("Dry run: Kontor publication attestation was not requested or checked");
        return ExitClass::Success;
    }
    if std::env::var_os("PASEO_AGENT_ID").is_some()
        && !fleet_publication(&facts, &selected.root, &repo_slug, &path)
    {
        return ExitClass::Code(1);
    }
    if runner::interrupted() {
        commit::error("Merge interrupted before any change");
        return ExitClass::Code(130);
    }
    let output = match gh::call_gh(&arguments, GH_TIMEOUT, false) {
        GhCall::Missing => {
            commit::error("GitHub CLI not found in PATH");
            commit::say("Install: https://cli.github.com/");
            return ExitClass::Unexpected;
        }
        GhCall::Interrupted => {
            commit::error("Merge interrupted before any change");
            return ExitClass::Code(130);
        }
        GhCall::Output(output) => output,
    };
    if output.success() {
        commit::say(format!(
            "Squash-merged PR #{} at {}: {}",
            facts.number,
            short_sha(&facts.head_sha),
            gh::safe_text(&facts.url)
        ));
        return ExitClass::Success;
    }
    let recovery_selector = if facts.number > 0 {
        facts.number.to_string()
    } else {
        selector.clone()
    };
    if output.interrupted || runner::interrupted() {
        commit::error("Merge interrupted after the request was sent");
        commit::say(format!(
            "Pull request state is unknown for PR #{} ({}); check: gh pr view {} --repo {} --json state,url",
            facts.number,
            gh::safe_text(&facts.url),
            gh::safe_text(&recovery_selector),
            gh::safe_text(&repo_slug)
        ));
        return ExitClass::Code(130);
    }
    let recovered = commit::recover_pr_state(&repo_slug, &recovery_selector);
    report_merge_failure(&facts, &repo_slug, &recovery_selector, &output, recovered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> PullRequestFacts {
        PullRequestFacts {
            number: 73,
            url: "https://github.com/example/one/pull/73".to_owned(),
            title: "EXM-60 Timeout merge".to_owned(),
            head_ref: "feat/EXM-60-merge".to_owned(),
            head_sha: "a".repeat(40),
            base_ref: "master".to_owned(),
            state: "OPEN".to_owned(),
            is_draft: false,
            body: String::new(),
        }
    }

    #[test]
    fn cleared_up_lost_merge_answer_is_success_also_after_timeout() {
        let output = gh::GhOutput {
            code: 124,
            timed_out: true,
            ..Default::default()
        };
        let url = "https://github.com/example/one/pull/73".to_owned();
        let class = report_merge_failure(
            &facts(),
            "example/one",
            "73",
            &output,
            Some(("MERGED".to_owned(), url)),
        );
        assert_eq!(class, ExitClass::Success);
        let class = report_merge_failure(
            &facts(),
            "example/one",
            "73",
            &output,
            Some((
                "OPEN".to_owned(),
                "https://github.com/example/one/pull/73".to_owned(),
            )),
        );
        assert_eq!(class, ExitClass::Code(124));
    }
}

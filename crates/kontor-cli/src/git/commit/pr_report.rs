//! Terminal-safe reporting for the pull-request create step.

use super::super::gh;
use super::report::{error, say, warn};
use super::target::Target;

pub(super) fn report_repo_access_hint(repo_slug: &str, output: &str) {
    if !output
        .to_lowercase()
        .contains("could not resolve to a repository with the name")
    {
        return;
    }
    let repo_slug = gh::safe_text(repo_slug);
    let owner = repo_slug.split('/').next().unwrap_or("");
    warn(format!("GitHub auth cannot access repository: {repo_slug}"));
    say(
        "The current GitHub token/account can reach github.com, but it does not have repository access for this owner.",
    );
    say(format!(
        "If you use a fine-grained PAT, create it for the '{owner}' resource owner instead of a personal account token."
    ));
    say(
        "Required repository permissions: Metadata (read), Contents/Code (read/write), Pull requests (read/write).",
    );
    say(
        "If the organization enforces SSO/SAML, authorize the token for that organization as well.",
    );
}

pub(super) fn report_unknown_state(repo_slug: &str, branch: &str, base_branch: &str) {
    let repo_slug = gh::safe_text(repo_slug);
    let branch = gh::safe_text(branch);
    let base_branch = gh::safe_text(base_branch);
    say(format!(
        "Pull request state is unknown for {repo_slug} branch '{branch}'"
    ));
    say(format!(
        "Check: gh pr list --repo {repo_slug} --head {branch} --base {base_branch} --state all"
    ));
}

pub(super) fn report_create_failure(target: &Target, repo_slug: &str, output: &gh::GhOutput) {
    if output.timed_out {
        error(format!(
            "GitHub PR creation timed out for {}",
            gh::safe_text(&target.label)
        ));
    } else {
        error("GitHub PR creation failed");
    }
    let detail = if output.stderr.trim().is_empty() {
        output.stdout.trim()
    } else {
        output.stderr.trim()
    };
    if let Some(first) = detail
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        say(gh::safe_text(first));
        report_repo_access_hint(repo_slug, detail);
    }
    if !output.timed_out && !output.interrupted {
        say("Authenticate with `gh auth login` or set GH_TOKEN/GITHUB_TOKEN");
    }
}

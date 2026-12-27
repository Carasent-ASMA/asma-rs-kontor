//! `kontor git commit --create-pr` with empty create answers and non-GitHub
//! remotes: re-read, require a confirmed PR, and skip the Jira transition.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};
use support::*;

fn transition() -> Value {
    json!({
        "id": "41",
        "name": "In Review",
        "to": {"name": "In Review", "statusCategory": {"key": "indeterminate", "name": "In Review"}}
    })
}

fn jira_fixture() -> (Fixture, JiraServer) {
    let server = JiraServer::start(vec![jira_issue(
        500,
        "EXM-20",
        "Bug",
        "PR answer test",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions("EXM-20", vec![transition()]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    (fixture, server)
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn commit_with_jira(
    fixture: &Fixture,
    server: &JiraServer,
    gh: &FakeGh,
    module: &Path,
    args: &[&str],
) -> Output {
    let mut command = gh.command(fixture, module);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("commit")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    command.args(args);
    command.output().unwrap()
}

fn pr_calls(gh: &FakeGh, action: &str) -> usize {
    gh.invocations()
        .into_iter()
        .filter(|call| call.argv.starts_with(&["pr".to_owned(), action.to_owned()]))
        .count()
}

fn open_list_calls(gh: &FakeGh) -> usize {
    gh.invocations()
        .into_iter()
        .filter(|call| {
            call.argv.starts_with(&["pr".to_owned(), "list".to_owned()])
                && call
                    .argv
                    .windows(2)
                    .any(|pair| pair[0] == "--state" && pair[1] == "open")
        })
        .count()
}

#[test]
fn empty_pr_create_output_rereads_open_pr_and_applies_transition() {
    let (fixture, server) = jira_fixture();
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-empty-open"]);
    staged(&module, "empty open\n");
    gh.set_command(
        "pr list open",
        json!([
            {"exit": 0, "stdout": "[]"},
            {
                "exit": 0,
                "stdout": "[{\"url\":\"https://github.com/example/one/pull/110\",\"title\":\"EXM-20 Empty open\",\"number\":110}]\n"
            }
        ]),
    );
    gh.set_command("pr create", json!([{"exit": 0, "stdout": ""}]));
    let output = commit_with_jira(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Empty open",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Pull request is open: https://github.com/example/one/pull/110"),
        "{text}"
    );
    assert!(
        text.contains("Jira issue transitioned: EXM-20 -> In Review (In Review)"),
        "{text}"
    );
    assert_eq!(server.changes().len(), 1, "{:?}", server.changes());
    assert_eq!(pr_calls(&gh, "create"), 1, "{:?}", gh.invocations());
    assert_eq!(open_list_calls(&gh), 2, "{:?}", gh.invocations());
}

#[test]
fn empty_pr_create_output_without_found_pr_exits_nonzero_and_skips_transition() {
    let (fixture, server) = jira_fixture();
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    git(
        &module,
        &["switch", "-q", "-c", "feat/EXM-20-empty-missing"],
    );
    staged(&module, "empty missing\n");
    gh.set_command(
        "pr list open",
        json!([
            {"exit": 0, "stdout": "[]"},
            {"exit": 0, "stdout": "[]"}
        ]),
    );
    gh.set_command(
        "pr list merged",
        json!([
            {"exit": 0, "stdout": "[]"},
            {"exit": 0, "stdout": "[]"}
        ]),
    );
    gh.set_command("pr create", json!([{"exit": 0, "stdout": ""}]));
    let output = commit_with_jira(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Empty missing",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Warning: No PRs were created after push"),
        "{text}"
    );
    assert!(
        text.contains(
            "Pull request state is unknown for example/one branch 'feat/EXM-20-empty-missing'"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "Commit and push already completed for shared/one; no pull request was confirmed open"
        ),
        "{text}"
    );
    assert!(
        text.contains("No pull request was created and no status change was applied"),
        "{text}"
    );
    assert!(
        text.contains(
            "Jira transition not applied because the pull request was not confirmed open"
        ),
        "{text}"
    );
    assert!(server.changes().is_empty(), "{:?}", server.changes());
    assert_eq!(pr_calls(&gh, "create"), 1, "{:?}", gh.invocations());
    assert_eq!(open_list_calls(&gh), 2, "{:?}", gh.invocations());
    assert!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/feat/EXM-20-empty-missing"
        )
        .is_some()
    );
}

#[test]
fn create_pr_with_non_github_remote_exits_nonzero_after_push_without_status_change() {
    let (fixture, server) = jira_fixture();
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "https://gitlab.com/example/one.git",
        ],
    );
    git(
        &module,
        &[
            "config",
            "remote.origin.pushurl",
            fixture.origin("shared/one").to_str().unwrap(),
        ],
    );
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-not-github"]);
    staged(&module, "not github\n");
    let output = commit_with_jira(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Not GitHub",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Warning: Remote host is not GitHub for repo"),
        "{text}"
    );
    assert!(
        text.contains("Warning: No PRs were created after push"),
        "{text}"
    );
    assert!(
        text.contains(
            "Commit and push already completed for shared/one; no pull request was confirmed open"
        ),
        "{text}"
    );
    assert!(
        text.contains("No pull request was created and no status change was applied"),
        "{text}"
    );
    assert!(
        text.contains(
            "Jira transition not applied because the pull request was not confirmed open"
        ),
        "{text}"
    );
    assert!(server.changes().is_empty(), "{:?}", server.changes());
    assert!(gh.invocations().is_empty(), "{:?}", gh.invocations());
    let sha = head(&module);
    assert_eq!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/feat/EXM-20-not-github"
        ),
        Some(sha)
    );
}

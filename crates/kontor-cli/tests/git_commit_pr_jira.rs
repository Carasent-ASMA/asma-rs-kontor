//! Jira transition behavior around the pull-request step of `kontor git commit`.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

fn transition(id: &str, name: &str, to_status: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "to": {"name": to_status, "statusCategory": {"key": "indeterminate", "name": to_status}}
    })
}

fn issue(key: &str, status_name: &str, category: &str) -> Value {
    let mut value = jira_issue(
        500,
        key,
        "Bug",
        "Transition test issue",
        "2026-01-01T00:00:00.000Z",
        &[],
    );
    value["fields"]["status"] = json!({
        "name": status_name,
        "statusCategory": {"key": category, "name": status_name}
    });
    value
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn status_reads(server: &JiraServer, key: &str) -> usize {
    server
        .requests()
        .into_iter()
        .filter(|request| {
            request.method == "GET" && request.path == format!("/rest/api/3/issue/{key}")
        })
        .count()
}

fn jira_commit(
    fixture: &Fixture,
    server: &JiraServer,
    gh: &FakeGh,
    cwd: &Path,
    args: &[&str],
) -> Output {
    let mut command = gh.command(fixture, cwd);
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

fn fixture_for(server: &JiraServer) -> (Fixture, FakeGh, std::path::PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    (fixture, gh, module)
}

#[test]
fn missing_branch_key_refuses_transition_before_commit_push_or_github() {
    let server = JiraServer::start(vec![issue("EXM-40", "Open", "new")]);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "releases/v1.2.3"]);
    staged(&module, "release\n");
    let base = head(&module);
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "fix: Prepare release",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Cannot infer Jira issue key from published repository"),
        "{text}"
    );
    assert!(text.contains("feat/EXM-6789-short-title"), "{text}");
    assert_eq!(head(&module), base);
    assert!(gh.invocations().is_empty());
    assert!(server.requests().is_empty());
    assert!(remote_ref(&fixture.origin("shared/one"), "refs/heads/releases/v1.2.3").is_none());
}

#[test]
fn done_issue_refuses_transition_before_commit_or_github() {
    let server = JiraServer::start(vec![issue("EXM-41", "Done", "done")]);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-41-transition"]);
    staged(&module, "done issue\n");
    let base = head(&module);
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Done issue",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Jira issue EXM-41 is in status 'Done' (Done category)"),
        "{text}"
    );
    assert!(
        text.contains("Refusing --transition before any push or PR"),
        "{text}"
    );
    assert!(
        text.contains("Use `kontor jira transition` for a deliberate reopen"),
        "{text}"
    );
    assert_eq!(head(&module), base);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(gh.invocations().is_empty());
    assert!(server.changes().is_empty());
}

#[test]
fn unreadable_jira_status_refuses_before_commit_or_github() {
    let server = JiraServer::start(vec![issue("EXM-42", "Open", "new")]);
    server.set_status(500);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-42-transition"]);
    staged(&module, "unreadable\n");
    let base = head(&module);
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Unreadable",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Cannot read Jira status for EXM-42 before publication"),
        "{text}"
    );
    assert!(text.contains("Reason:"), "{text}");
    assert!(text.contains("Details:"), "{text}");
    assert_eq!(head(&module), base);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(gh.invocations().is_empty());
}

#[test]
fn transition_applies_after_a_created_pr_and_prints_the_api_note() {
    let server = JiraServer::start(vec![issue("EXM-43", "Open", "new")]);
    server.set_transitions("EXM-43", vec![transition("41", "In Review", "In Review")]);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-43-transition"]);
    staged(&module, "transition\n");
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Transition me",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(status_reads(&server, "EXM-43") >= 1);
    assert_eq!(server.changes().len(), 1, "{:?}", server.changes());
    assert_eq!(server.changes()[0].method, "POST");
    assert!(text.contains("Created GitHub PR:"), "{text}");
    assert!(
        text.contains("Jira issue transitioned: EXM-43 -> In Review (In Review)"),
        "{text}"
    );
    assert!(
        text.contains("Note: Jira transition was applied immediately via Jira API"),
        "{text}"
    );
    assert!(
        text.contains("GitHub PR creation does not apply Jira transitions automatically in the GitHub UI; this transition was applied directly via Jira API."),
        "{text}"
    );
    assert!(
        text.contains("Commit flow complete for shared/one"),
        "{text}"
    );
    assert_eq!(
        head(&module),
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-43-transition"]
        )
    );
}

#[test]
fn transition_applies_after_reusing_an_open_pr() {
    let server = JiraServer::start(vec![issue("EXM-44", "Open", "new")]);
    server.set_transitions("EXM-44", vec![transition("41", "In Review", "In Review")]);
    let (fixture, gh, module) = fixture_for(&server);
    feature_with_commit(&module, "feat/EXM-44-reuse", "feat: Reuse for transition");
    gh.set_command(
        "pr list open",
        json!([{
            "exit": 0,
            "stdout": "[{\"url\":\"https://github.com/example/one/pull/60\",\"title\":\"EXM-44 Reuse for transition\",\"number\":60}]\n"
        }]),
    );
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &["--push", "--create-pr", "--transition", "In Review"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("GitHub PR already exists: https://github.com/example/one/pull/60"),
        "{text}"
    );
    assert_eq!(server.changes().len(), 1);
    assert!(
        text.contains("Jira issue transitioned: EXM-44 -> In Review (In Review)"),
        "{text}"
    );
}

#[test]
fn merged_stop_does_not_apply_transition_and_exits_one() {
    let server = JiraServer::start(vec![issue("EXM-45", "Open", "new")]);
    server.set_transitions("EXM-45", vec![transition("41", "In Review", "In Review")]);
    let (fixture, gh, module) = fixture_for(&server);
    let head_oid = feature_with_commit(&module, "feat/EXM-45-merged", "feat: Merged stop");
    let merged = json!([{
        "exit": 0,
        "stdout": format!(
            "[{{\"url\":\"https://github.com/example/one/pull/78\",\"number\":78,\"headRefOid\":\"{head_oid}\"}}]\n"
        )
    }]);
    gh.set_command("pr list merged", merged);
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
            "--pr-title",
            "EXM-45 Merged stop",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Jira transition 'In Review' not applied: the branch HEAD is already merged in https://github.com/example/one/pull/78"), "{text}");
    assert!(
        text.contains("No pull request was opened for already-merged work"),
        "{text}"
    );
    assert!(
        text.contains("Warning: GitHub PR already merged: https://github.com/example/one/pull/78"),
        "{text}"
    );
    assert!(server.changes().is_empty(), "{:?}", server.changes());
    assert!(status_reads(&server, "EXM-45") >= 1);
}

#[test]
fn failed_pr_creation_never_applies_transition_and_states_what_happened() {
    let server = JiraServer::start(vec![issue("EXM-46", "Open", "new")]);
    server.set_transitions("EXM-46", vec![transition("41", "In Review", "In Review")]);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-46-fail"]);
    staged(&module, "fail pr\n");
    gh.set_command(
        "pr list open",
        json!([{"exit": 0, "stdout": "[]"}, {"exit": 0, "stdout": "[]"}]),
    );
    gh.set_command(
        "pr list merged",
        json!([{"exit": 0, "stdout": "[]"}, {"exit": 0, "stdout": "[]"}]),
    );
    gh.set_command(
        "pr create",
        json!([{"exit": 5, "stderr": "forge unavailable"}]),
    );
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Fail PR",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(5), "{text}");
    assert!(
        text.contains(
            "Commit and push already completed for shared/one; no pull request was confirmed open"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "Jira transition not applied because the pull request was not confirmed open"
        ),
        "{text}"
    );
    assert!(server.changes().is_empty(), "{:?}", server.changes());
    assert!(status_reads(&server, "EXM-46") >= 1);
}

#[test]
fn dry_run_previews_transition_without_changing_anything() {
    let server = JiraServer::start(vec![issue("EXM-47", "Open", "new")]);
    server.set_transitions("EXM-47", vec![transition("41", "In Review", "In Review")]);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-47-dry"]);
    staged(&module, "dry transition\n");
    let base = head(&module);
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Dry transition",
            "--push",
            "--create-pr",
            "--dry-run",
            "--transition",
            "In Review",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("[dry-run] would transition EXM-47 via 41 (In Review) -> In Review"),
        "{text}"
    );
    assert_eq!(head(&module), base);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(remote_ref(&fixture.origin("shared/one"), "refs/heads/feat/EXM-47-dry").is_none());
    assert!(server.changes().is_empty(), "{:?}", server.changes());
    assert_eq!(
        gh.invocations()
            .into_iter()
            .filter(|call| call
                .argv
                .starts_with(&["pr".to_owned(), "create".to_owned()]))
            .count(),
        0
    );
}

#[test]
fn empty_transition_is_ignored_for_flags_reads_and_apply() {
    let server = JiraServer::start(vec![issue("EXM-48", "Open", "new")]);
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-48-empty"]);
    staged(&module, "empty transition\n");
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &["-m", "feat: Empty transition", "--transition", ""],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(server.requests().is_empty(), "{:?}", server.requests());

    staged(&module, "publish\n");
    let output = jira_commit(
        &fixture,
        &server,
        &gh,
        &module,
        &[
            "-m",
            "feat: Publish",
            "--push",
            "--create-pr",
            "--transition",
            "",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Created GitHub PR:"), "{text}");
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

#[test]
fn ctrl_c_during_status_read_ends_before_any_commit() {
    let server = JiraServer::start(vec![issue("EXM-49", "Open", "new")]);
    server.set_delay(Duration::from_secs(30));
    let (fixture, gh, module) = fixture_for(&server);
    git(&module, &["switch", "-q", "-c", "feat/EXM-49-interrupt"]);
    staged(&module, "interrupt pre-read\n");
    let base = head(&module);
    let mut command: Command = gh.command(&fixture, &module);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("commit")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args([
            "-m",
            "feat: Interrupted",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ]);
    let child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && server.requests().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!server.requests().is_empty(), "status read was sent");
    let started = Instant::now();
    send_int(child.id());
    let output = child.wait_with_output().unwrap();
    let elapsed = started.elapsed();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(130), "{text}");
    assert!(elapsed < Duration::from_secs(5), "took {elapsed:?}");
    assert!(
        text.contains("Commit interrupted before any change"),
        "{text}"
    );
    assert_eq!(head(&module), base);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(gh.invocations().is_empty());
}

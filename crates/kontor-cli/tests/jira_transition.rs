//! `kontor jira transition`: target selection, one change, read-back and safety.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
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

fn open_issue() -> Value {
    let mut issue = jira_issue(
        500,
        "EXM-31",
        "Bug",
        "Transition me",
        "2026-01-01T00:00:00.000Z",
        &[],
    );
    issue["fields"]["status"] = json!({
        "name": "Open",
        "statusCategory": {"key": "new", "name": "To Do"}
    });
    issue
}

fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    (fixture, module)
}

fn run_transition(fixture: &Fixture, module: &Path, server: &JiraServer, args: &[&str]) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, &server.url);
    command.arg("jira").arg("transition");
    command.arg("--config-dir").arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

fn wait_for_child(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("child did not exit within 5 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for<F: Fn() -> bool>(condition: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn transition_selects_one_target_and_reads_the_status_after_the_change() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions(
        "EXM-31",
        vec![
            transition("31", "Start Development", "In Progress"),
            transition("32", "Review", "In Review"),
        ],
    );
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "In Progress"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ Jira issue transitioned: EXM-31 -> In Progress (Start Development)\n"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert!(
        requests[0]
            .path
            .ends_with("/rest/api/3/issue/EXM-31/transitions")
    );
    assert_eq!(requests[1].method, "POST");
    assert_eq!(
        requests[1].body.as_deref(),
        Some("{\"transition\":{\"id\":\"31\"}}")
    );
    assert_eq!(requests[2].method, "GET");
    assert!(requests[2].path.ends_with("/rest/api/3/issue/EXM-31"));
    assert!(requests[2].query.contains("fields=status"));
    assert_eq!(server.changes().len(), 1);
}

#[test]
fn transition_accepts_id_normalized_name_and_unique_partial() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions(
        "EXM-31",
        vec![
            transition("31", "Start Development", "In Progress"),
            transition("32", "Review", "In Review"),
        ],
    );
    let (fixture, module) = fixture_for(&server);
    for query in ["31", "start development", "in-progress", "progress"] {
        let output = run_transition(
            &fixture,
            &module,
            &server,
            &["exm-31", "--to", query, "--dry-run"],
        );
        assert_eq!(output.status.code(), Some(0), "{query}: {output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "ℹ [dry-run] would transition EXM-31 via 31 (Start Development) -> In Progress\n",
            "{query}"
        );
    }
    assert!(server.changes().is_empty(), "dry-run must never write");
    assert!(server.requests().iter().all(|request| {
        request
            .path
            .ends_with("/rest/api/3/issue/EXM-31/transitions")
    }));
}

#[test]
fn transition_refuses_none_and_several_matches_with_the_target_list() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions(
        "EXM-31",
        vec![
            transition("1", "In Development", "In Development"),
            transition("2", "In-Development", "In-Development"),
        ],
    );
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "development"],
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("❌ Transition not found: development"),
        "{stderr}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("ℹ Available transitions:"), "{stdout}");
    assert!(
        stdout.contains("› - 1 · In Development -> In Development"),
        "{stdout}"
    );
    assert!(
        stdout.contains("› - 2 · In-Development -> In-Development"),
        "{stdout}"
    );
    assert!(server.changes().is_empty());

    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "nowhere"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Available transitions:")
    );
    assert!(server.changes().is_empty());
}

#[test]
fn transition_with_no_available_moves_sends_no_post() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", Vec::new());
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "In Progress"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("❌ Transition not found: In Progress")
    );
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert_eq!(server.requests().len(), 1);
    assert!(server.changes().is_empty());
}

#[test]
fn transition_accepts_a_bare_numeric_key() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(&fixture, &module, &server, &["500", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ Jira issue transitioned: 500 -> In Progress (Start)\n"
    );
    let requests = server.requests();
    assert!(
        requests[0]
            .path
            .ends_with("/rest/api/3/issue/500/transitions")
    );
    assert!(requests[2].path.ends_with("/rest/api/3/issue/500"));
    assert_eq!(server.changes().len(), 1);
}

#[test]
fn transition_never_claims_success_when_readback_disagrees() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    server.set_apply_changes(false);
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .contains("Jira transition result unconfirmed: EXM-31 status is Open, not In Progress"),
        "{stderr}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(
            "The result is unknown; check the issue status with: kontor jira search --query EXM-31"
        ),
        "{stdout}"
    );
    assert!(!stdout.contains("Jira issue transitioned"));
    assert_eq!(server.changes().len(), 1);
}

#[test]
fn transition_http_failure_is_safe_and_posts_once() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    server.set_post_status(400);
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(1));
    let combined = combined(&output);
    assert!(
        combined.contains("Jira transition failed: http 400"),
        "{combined:?}"
    );
    assert!(!combined.contains(JIRA_EMAIL), "{combined:?}");
    assert!(!combined.contains(JIRA_TOKEN), "{combined:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(
        server.requests().len(),
        2,
        "no status read after rejected POST"
    );
}

#[test]
fn transition_refuses_governed_work_before_any_request_and_allows_dry_run() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);

    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.env("EXM_ORCHESTRATION_SURFACE", "kontor");
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(server.requests().len(), 0, "no request before refusal");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr,
        "❌ Jira transition failed: legacy_connector_unavailable\n"
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ direct Jira writes moved to Kontor; use the native Kontor Jira materialization or ticket-reconciliation operation, or run on the Paseo-direct surface (EXM_ORCHESTRATION_SURFACE=paseo) where the CLI writes Jira itself\n"
    );

    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.env("EXM_ORCHESTRATION_SURFACE", "kontor");
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start", "--dry-run"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(server.requests().len(), 1);
    assert!(server.changes().is_empty());

    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.env("KONTOR_AUTH", "seat-token");
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start"]);
    let before = server.requests().len();
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(server.requests().len(), before);

    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.env("EXM_ORCHESTRATION_SURFACE", "weird");
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start"]);
    let before = server.requests().len();
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(server.requests().len(), before);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("EXM_ORCHESTRATION_SURFACE=weird"),
        "{stderr}"
    );
    assert!(!combined(&output).contains(JIRA_TOKEN));

    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.env("EXM_ORCHESTRATION_SURFACE", "paseo");
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(server.changes().len(), 1);
}

#[test]
fn transition_already_at_the_wanted_status_follows_the_offered_transitions() {
    // Today's CLI only selects from live transitions; it has no special case
    // for a status that is already the target.
    let mut issue = open_issue();
    issue["fields"]["status"] = json!({
        "name": "In Progress",
        "statusCategory": {"key": "indeterminate", "name": "In Progress"}
    });
    let server = JiraServer::start(vec![issue]);
    let (fixture, module) = fixture_for(&server);

    // If Jira offers no transition, nothing is posted and the lookup fails.
    server.set_transitions("EXM-31", Vec::new());
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "In Progress"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(server.changes().is_empty());

    // If Jira offers a transition to that same status, it is applied once.
    server.set_transitions("EXM-31", vec![transition("41", "Stay", "In Progress")]);
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "In Progress"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ Jira issue transitioned: EXM-31 -> In Progress (Stay)\n"
    );
    assert_eq!(server.changes().len(), 1);
}

#[test]
fn transition_interrupt_before_post_and_after_send_reports_unknown() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);

    // Ctrl+C while reading transitions: no POST, clean 130.
    server.set_delay(Duration::from_secs(30));
    let stdout_path = fixture.temp.path().join("tr-before-out");
    let stderr_path = fixture.temp.path().join("tr-before-err");
    let mut command: Command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start"]);
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for(|| !server.requests().is_empty(), "transition list request");
    let started = Instant::now();
    send_int(child.id());
    let status = wait_for_child(&mut child);
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(
        std::fs::read_to_string(&stderr_path)
            .unwrap()
            .contains("Jira transition interrupted")
    );
    assert!(server.changes().is_empty());

    // Ctrl+C after the POST was sent: immediate 130, result unknown, no retry.
    server.set_delay(Duration::from_millis(0));
    server.set_apply_delay(Duration::from_secs(30));
    let stdout_path = fixture.temp.path().join("tr-after-out");
    let stderr_path = fixture.temp.path().join("tr-after-err");
    let mut command: Command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(["EXM-31", "--to", "Start"]);
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for(|| !server.changes().is_empty(), "transition POST");
    let started = Instant::now();
    send_int(child.id());
    let status = wait_for_child(&mut child);
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    let stderr = std::fs::read_to_string(&stderr_path).unwrap();
    assert!(
        stderr.contains("Jira transition interrupted after the change was sent"),
        "{stderr}"
    );
    let stdout = std::fs::read_to_string(&stdout_path).unwrap();
    assert!(stdout.contains("result is unknown"), "{stdout}");
    assert!(
        stdout.contains("kontor jira search --query EXM-31"),
        "{stdout}"
    );
    assert_eq!(
        server.changes().len(),
        1,
        "Ctrl+C must not send a second POST"
    );
}

#[test]
fn transition_plain_text_sanitizes_control_characters_and_redacts_login() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions(
        "EXM-31",
        vec![transition(
            "31",
            &format!("Move\n\u{1b}[31m {JIRA_TOKEN}"),
            "In\nProgress",
        )],
    );
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "31", "--dry-run"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout,
        "ℹ [dry-run] would transition EXM-31 via 31 (Move  [31m [redacted]) -> In Progress\n"
    );
    assert!(!stdout.contains('\u{1b}'), "{stdout:?}");
    assert!(!stdout.contains(JIRA_TOKEN), "{stdout:?}");
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "nowhere"]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("› - 31 · Move  [31m [redacted] -> In Progress\n"),
        "{stdout:?}"
    );
    assert!(!stdout.contains(JIRA_TOKEN), "{stdout:?}");
    assert!(!stdout.contains('\u{1b}'), "{stdout:?}");
    assert!(server.changes().is_empty());
}

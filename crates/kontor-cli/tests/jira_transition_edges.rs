//! Refused transition answers, read-back truth and request validation.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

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

#[test]
fn transition_unmapped_client_error_is_refused_without_a_status_read() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);
    for status in [408u16, 409, 422] {
        server.set_post_status(status);
        let requests_before = server.requests().len();
        let changes_before = server.changes().len();
        let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
        assert_eq!(output.status.code(), Some(1), "{status}: {output:?}");
        let combined = combined(&output);
        assert!(
            combined.contains(&format!("Jira transition failed: http {status}")),
            "{status}: {combined:?}"
        );
        assert!(
            !combined.contains("answer was lost"),
            "{status}: {combined:?}"
        );
        assert!(
            !combined.contains("network error"),
            "{status}: {combined:?}"
        );
        assert_eq!(server.requests().len(), requests_before + 2, "{status}");
        assert_eq!(server.changes().len(), changes_before + 1, "{status}");
        let requests = server.requests();
        assert!(requests.last().unwrap().method == "POST", "{status}");
    }
}

#[test]
fn transition_lookup_unmapped_status_uses_the_http_number() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);
    for status in [408u16, 409, 422] {
        server.set_status(status);
        let requests_before = server.requests().len();
        let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
        assert_eq!(output.status.code(), Some(1), "{status}: {output:?}");
        let combined_output = combined(&output);
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.contains(&format!("ℹ Reason: http {status}")),
            "{status}: {stdout:?}"
        );
        assert!(
            stdout.contains("ℹ Details: Jira rejected transition list request"),
            "{status}: {stdout:?}"
        );
        assert!(
            !combined_output.contains("network error"),
            "{status}: {combined_output:?}"
        );
        assert_eq!(server.requests().len(), requests_before + 1, "{status}");
        assert!(server.changes().is_empty(), "{status}");
    }
    server.set_status(0);
}

#[test]
fn transition_readback_without_a_status_name_is_not_a_change() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions(
        "EXM-31",
        vec![json!({
            "id": "31",
            "name": "Blank",
            "to": {"name": "", "statusCategory": {"key": "indeterminate", "name": "In Progress"}}
        })],
    );
    let (fixture, module) = fixture_for(&server);
    for (label, status) in [
        (
            "missing name",
            json!({"statusCategory": {"key": "indeterminate", "name": "In Progress"}}),
        ),
        (
            "empty name",
            json!({"name": "", "statusCategory": {"key": "indeterminate", "name": "In Progress"}}),
        ),
    ] {
        server.set_readback_status(status);
        let changes_before = server.changes().len();
        let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Blank"]);
        assert_eq!(output.status.code(), Some(1), "{label}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            stderr.contains("Jira transition status could not be read")
                && stderr.contains("Jira status payload has no status.name"),
            "{label}: {stderr:?}"
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.contains("The result is unknown"),
            "{label}: {stdout:?}"
        );
        assert!(
            !stdout.contains("Jira issue transitioned"),
            "{label}: {stdout:?}"
        );
        assert_eq!(server.changes().len(), changes_before + 1, "{label}");
    }
}

#[test]
fn transition_readback_without_a_status_category_is_not_a_change() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);
    for (label, status, message) in [
        (
            "missing object",
            json!({"name": "In Progress"}),
            "Jira status payload has no statusCategory object",
        ),
        (
            "missing key",
            json!({"name": "In Progress", "statusCategory": {"name": "In Progress"}}),
            "Jira status payload has no statusCategory.key",
        ),
    ] {
        server.set_readback_status(status);
        let changes_before = server.changes().len();
        let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
        assert_eq!(output.status.code(), Some(1), "{label}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{label}: {stderr:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            !stdout.contains("Jira issue transitioned"),
            "{label}: {stdout:?}"
        );
        assert_eq!(server.changes().len(), changes_before + 1, "{label}");
    }
}

#[test]
fn transition_exact_tie_refuses_before_partial_matching() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions(
        "EXM-31",
        vec![
            transition("1", "In Dev", "Alpha"),
            transition("2", "InDevExtra", "In Dev"),
        ],
    );
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "indev"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("❌ Transition not found: indev"));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("ℹ Available transitions:"), "{stdout}");
    assert!(stdout.contains("› - 1 · In Dev -> Alpha"), "{stdout}");
    assert!(stdout.contains("› - 2 · InDevExtra -> In Dev"), "{stdout}");
    assert_eq!(server.requests().len(), 1);
    assert!(server.changes().is_empty());
}

#[test]
fn transition_sharp_s_target_matches_double_s() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("1", "Große Straße", "Fertig")]);
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(
        &fixture,
        &module,
        &server,
        &["EXM-31", "--to", "grosse strasse", "--dry-run"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ [dry-run] would transition EXM-31 via 1 (Große Straße) -> Fertig\n"
    );
    assert!(server.changes().is_empty());
}

#[test]
fn transition_invalid_key_and_oversized_id_are_invalid_requests() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);

    let output = run_transition(&fixture, &module, &server, &["EXM-X", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("ℹ Reason: invalid request"), "{stdout:?}");
    assert!(
        stdout.contains("ℹ Details: the issue key is not a Jira issue key"),
        "{stdout:?}"
    );
    assert!(server.requests().is_empty());

    let oversized = "x".repeat(65);
    server.set_transitions(
        "EXM-31",
        vec![transition(&oversized, "Start", "In Progress")],
    );
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let combined = combined(&output);
    assert!(
        combined.contains("Jira transition failed: invalid request"),
        "{combined:?}"
    );
    assert!(
        combined.contains("the transition id is empty, oversized or contains a control character"),
        "{combined:?}"
    );
    assert!(server.changes().is_empty());
    assert_eq!(
        server.requests().len(),
        1,
        "only the transition list was read"
    );
}

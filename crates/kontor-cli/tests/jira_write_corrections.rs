//! Corrections for Jira write refusals and create read-back semantics.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use std::time::{Duration, Instant};

use kontor_jira::markdown::{canonical_adf_hash, markdown_to_adf};
use serde_json::{Value, json};
use support::*;
use write_support::*;

const AUTH_ECHO: &str = "amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==";

fn description_issue(document: Value) -> Value {
    let mut issue = issue_with(json!({}));
    issue["fields"]["description"] = document;
    issue["fields"]["assignee"] = json!({"accountId": "old"});
    issue
}

fn create_args(summary: &str) -> Vec<&str> {
    vec![
        "--type",
        "docs",
        "--summary",
        summary,
        "--description",
        "D",
        "--no-assignee",
    ]
}

#[test]
fn write_refusals_show_safe_bounded_jira_reason_and_never_raw_body() {
    for status in [400u16, 401, 403, 404, 429] {
        let server = JiraServer::start(vec![]);
        server.set_post_status(status);
        server.set_error_body(json!({
            "errorMessages": [format!("reason for {status}: {JIRA_EMAIL} {JIRA_TOKEN} Basic {AUTH_ECHO} \u{1b}[31m line1\nline2")],
            "errors": {"customfield_10251": "Product is required"}
        }));
        let (fixture, module) = fixture_for(&server);
        let output = run(
            &fixture,
            &module,
            &server,
            "create",
            &create_args("Rejected"),
        );
        assert_eq!(output.status.code(), Some(1), "{status}: {output:?}");
        assert_eq!(server.changes().len(), 1);
        assert_eq!(server.requests().len(), 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("({status})")),
            "{status}: {stderr}"
        );
        assert!(
            stderr.contains(&format!(
                "reason for {status}: {JIRA_EMAIL} [redacted] [redacted]"
            )),
            "{status}: {stderr}"
        );
        assert!(!stderr.contains(AUTH_ECHO), "{status}: {stderr}");
        assert!(stderr.contains("[31m line1 line2"), "{status}: {stderr}");
        assert!(
            stderr.contains("customfield_10251: Product is required"),
            "{status}: {stderr}"
        );
        assert!(stderr.contains(JIRA_EMAIL), "{status}: {stderr}");
        assert!(!stderr.contains(JIRA_TOKEN), "{status}: {stderr}");
        assert!(!stderr.contains('\u{1b}'), "{status}: {stderr:?}");
        assert_eq!(stderr.trim_end().lines().count(), 1, "{status}: {stderr:?}");
    }

    let server = JiraServer::start(vec![]);
    server.set_post_status(400);
    let long = format!("too long {}", "x".repeat(700));
    server.set_error_body(json!({"errors": {"summary": long}}));
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &create_args("Long reason"),
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr.split_once("(400): ").unwrap().1.trim_end();
    assert!(reason.chars().count() <= 501, "{}", reason.chars().count());
    assert!(reason.ends_with('…'), "{reason}");
    assert!(!reason.contains(&"x".repeat(501)), "{reason}");

    let server = JiraServer::start(vec![]);
    server.set_post_status(400);
    server.set_error_body(json!({"unexpected": "RAW_BODY_SECRET_123"}));
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &create_args("Shape missing"),
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("(400)"), "{stderr}");
    assert!(!stderr.contains("RAW_BODY_SECRET_123"), "{stderr}");

    let server = JiraServer::start(vec![]);
    server.set_raw_response(400, "PLAIN_RAW_BODY_456");
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &create_args("Plain body"),
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("(400)"), "{stderr}");
    assert!(!stderr.contains("PLAIN_RAW_BODY_456"), "{stderr}");
}

#[test]
fn describe_and_assign_refusals_show_jira_reason_but_never_raw_body() {
    let old = markdown_to_adf("old body").unwrap();

    let server = JiraServer::start(vec![description_issue(old.clone())]);
    server.set_post_status(400);
    server.set_error_body(json!({
        "errorMessages": [format!("Update refused {JIRA_EMAIL} \u{1b}[31m")],
        "errors": {"description": "Description is too long"}
    }));
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "new.md", "new body\n");
    let hash = canonical_adf_hash(&old);
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &[
            "--description-file",
            &file,
            "--expect-hash",
            &hash,
            "--",
            "EXM-31",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("http 400"), "{stderr}");
    assert!(
        stderr.contains(&format!("Update refused {JIRA_EMAIL}")),
        "{stderr}"
    );
    assert!(!stderr.contains(JIRA_TOKEN), "{stderr}");
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
    assert!(
        stderr.contains("description: Description is too long"),
        "{stderr}"
    );
    assert_eq!(server.changes().len(), 1);

    let server = JiraServer::start(vec![description_issue(old.clone())]);
    server.set_post_status(400);
    server.set_error_body(json!({"unexpected": "DESCRIBE_RAW_SECRET"}));
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "new.md", "new body\n");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &[
            "--description-file",
            &file,
            "--expect-hash",
            &hash,
            "--",
            "EXM-31",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("http 400"), "{stderr}");
    assert!(!stderr.contains("DESCRIBE_RAW_SECRET"), "{stderr}");

    let server = JiraServer::start(vec![description_issue(old.clone())]);
    server.set_post_status(403);
    server.set_error_body(
        json!({"errors": {"assignee": format!("No permission to assign {JIRA_TOKEN}")}}),
    );
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("http 403"), "{stderr}");
    assert!(
        stderr.contains("assignee: No permission to assign [redacted]"),
        "{stderr}"
    );
    assert!(!stderr.contains(JIRA_TOKEN), "{stderr}");
    assert_eq!(server.changes().len(), 1);

    let server = JiraServer::start(vec![description_issue(old)]);
    server.set_post_status(400);
    server.set_error_body(json!({"unexpected": "ASSIGN_RAW_SECRET"}));
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("http 400"), "{stderr}");
    assert!(!stderr.contains("ASSIGN_RAW_SECRET"), "{stderr}");
    assert_eq!(server.changes().len(), 1);
}

#[test]
fn create_readback_ignores_defaults_and_normalizes_summary_and_type() {
    let server = JiraServer::start(vec![]);
    server.set_readback_extra(json!({
        "summary": "  Padded  ",
        "issuetype": {"name": "tAsK"},
        "labels": ["Extra", "automation"],
        "assignee": {"accountId": "default-acct"},
        "parent": {"key": "EXM-0"}
    }));
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &[
            "--type",
            "docs",
            "--summary",
            "Padded",
            "--description",
            "D",
            "--label",
            "Extra",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("✅ Created EXM-101\nℹ {}/browse/EXM-101\n", server.url)
    );
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 2);

    let server = JiraServer::start(vec![]);
    server.set_readback_extra(json!({"labels": ["Other"]}));
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &[
            "--type",
            "docs",
            "--summary",
            "Label differs",
            "--description",
            "D",
            "--label",
            "Extra",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("labels"), "{stderr}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Created EXM-101"));

    let server = JiraServer::start(vec![]);
    server.set_readback_extra(json!({"parent": {"key": "EXM-9"}}));
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &[
            "--type",
            "docs",
            "--summary",
            "Parent sent",
            "--description",
            "D",
            "--parent",
            "exm-1",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("parent"), "{stderr}");
}

#[test]
fn create_readback_interrupt_after_key_prints_created_and_exits_130() {
    let server = JiraServer::start(vec![]);
    server.set_issue_delay(Duration::from_secs(30));
    let (fixture, module) = fixture_for(&server);
    let stdout_path = fixture.temp.path().join("readback-out");
    let stderr_path = fixture.temp.path().join("readback-err");
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.args(["jira", "create", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(create_args("Readback interrupt"));
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for(|| server.requests().len() >= 2, "create readback GET");
    assert_eq!(server.changes().len(), 1);
    let started = Instant::now();
    send_int(child.id());
    let status = wait_for_child(&mut child);
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    let stdout = std::fs::read_to_string(&stdout_path).unwrap();
    assert!(
        stdout.contains(&format!(
            "✅ Created EXM-101\nℹ {}/browse/EXM-101\n",
            server.url
        )),
        "{stdout}"
    );
    assert!(!stdout.contains("may exist"), "{stdout}");
    let stderr = std::fs::read_to_string(&stderr_path).unwrap();
    assert!(
        stderr.contains("interrupted while reading back after the issue was created"),
        "{stderr}"
    );
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 2);
}

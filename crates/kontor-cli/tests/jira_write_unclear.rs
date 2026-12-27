//! Truthful text when a create answer is accepted but has no key or cannot be
//! read, and when a describe or assign read-back cannot be read.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use serde_json::Value;
use support::*;
use write_support::*;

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

fn assert_saved_once_and_may_exist(
    server: &JiraServer,
    output: &std::process::Output,
    summary: &str,
) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(server.changes().len(), 1, "one POST only");
    assert_eq!(server.requests().len(), 1, "no readback without a key");
    let issues = server.state.issues.lock().unwrap();
    assert_eq!(issues.len(), 1, "the stand-in saved the issue");
    assert_eq!(issues[0]["fields"]["summary"], summary);
    drop(issues);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "ℹ The issue may exist; check with: kontor jira search --query \"{summary}\"\nℹ Configured tracker: {}\n",
            server.url
        )
    );
}

fn description_issue(document: Value) -> Value {
    let mut issue = issue_with(serde_json::json!({}));
    issue["fields"]["description"] = document;
    issue["fields"]["assignee"] = serde_json::json!({"accountId": "old"});
    issue
}

#[test]
fn create_201_json_without_key_says_accepted_but_no_key_and_may_exist() {
    for body in [r#"{"id":"1"}"#, "{}"] {
        let server = JiraServer::start(vec![]);
        server.set_saved_create_answer(201, body);
        let (fixture, module) = fixture_for(&server);
        let output = run(&fixture, &module, &server, "create", &create_args("No key"));
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "❌ Jira create failed: Jira issue create failed: Jira accepted the request but did not return an issue key\n"
        );
        assert!(
            !combined(&output).contains("non-JSON payload"),
            "{output:?}"
        );
        assert_saved_once_and_may_exist(&server, &output, "No key");
    }
}

#[test]
fn create_201_non_json_says_answer_could_not_be_read_and_may_exist() {
    let server = JiraServer::start(vec![]);
    server.set_saved_create_answer(201, "{not json");
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &create_args("Not JSON"),
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "❌ Jira create failed: Jira issue create failed: Jira accepted the request but the answer could not be read\n"
    );
    assert!(!combined(&output).contains("rejected"), "{output:?}");
    assert_saved_once_and_may_exist(&server, &output, "Not JSON");
}

#[test]
fn create_201_truncated_body_says_answer_could_not_be_read_and_may_exist() {
    let server = JiraServer::start(vec![]);
    server.set_saved_create_truncated_answer(201, r#"{"id":"1""#);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "create",
        &create_args("Cut off"),
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "❌ Jira create failed: Jira issue create failed: Jira accepted the request but the answer could not be read\n"
    );
    assert!(!combined(&output).contains("rejected"), "{output:?}");
    assert_saved_once_and_may_exist(&server, &output, "Cut off");
}

#[test]
fn describe_and_assign_readback_after_2xx_says_answer_could_not_be_read() {
    let old = kontor_jira::markdown::markdown_to_adf("old body").unwrap();
    let hash = kontor_jira::markdown::canonical_adf_hash(&old);

    let server = JiraServer::start(vec![description_issue(old)]);
    server.set_readback_truncated_after_write(200, r#"{"id":"31""#);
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
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "❌ Jira describe failed: description unverified: read back failed (invalid response: Jira accepted the request but the answer could not be read)\n"
    );
    assert!(!combined(&output).contains("rejected"), "{output:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 3);

    let server = JiraServer::start(vec![description_issue(
        kontor_jira::markdown::markdown_to_adf("x").unwrap(),
    )]);
    server.set_readback_truncated_after_write(200, r#"{"id":"31""#);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "❌ Jira assign failed: assignee unverified: read back failed (invalid response: Jira accepted the request but the answer could not be read)\n"
    );
    assert!(!combined(&output).contains("rejected"), "{output:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 2);
}

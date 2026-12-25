//! `kontor jira assign`: account targets, one write, read-back and safety.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use kontor_jira::markdown::markdown_to_adf;
use serde_json::{Value, json};
use support::*;
use write_support::*;

fn description_issue(document: Value) -> Value {
    let mut issue = issue_with(json!({}));
    issue["fields"]["description"] = document;
    issue["fields"]["assignee"] = json!({"accountId": "old"});
    issue
}

#[test]
fn assign_dry_run_self_and_explicit_targets_do_not_write() {
    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--dry-run", "--", "exm-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ would set EXM-31 assignee to test-account\n"
    );
    assert_eq!(server.requests().len(), 1);
    assert!(server.requests()[0].path.ends_with("/rest/api/3/myself"));
    assert!(server.changes().is_empty());

    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-9", "--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ would set EXM-31 assignee to acct-9\n"
    );
    assert_eq!(server.requests().len(), 1);
    assert!(server.changes().is_empty());
}

#[test]
fn assign_writes_once_and_confirms_set_and_clear() {
    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "✅ EXM-31 assignee set to acct-1\n"
    );
    let changes = server.changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].method, "PUT");
    assert_eq!(
        changes[0].body.as_deref(),
        Some("{\"fields\":{\"assignee\":{\"accountId\":\"acct-1\"}}}")
    );
    assert_eq!(server.requests().len(), 2);
    assert_eq!(server.requests()[1].method, "GET");
    assert!(server.requests()[1].query.contains("fields=assignee"));

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--unassign", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "✅ EXM-31 assignee set to nobody\n"
    );
    assert_eq!(
        server.changes()[0].body.as_deref(),
        Some("{\"fields\":{\"assignee\":null}}")
    );
}

#[test]
fn assign_refuses_conflict_mismatch_lost_answer_and_bad_identity() {
    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--unassign", "--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(server.requests().is_empty());

    server.set_apply_changes(false);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("assignee not confirmed"), "{stderr}");
    assert!(stderr.contains("unverified"), "{stderr}");
    assert_eq!(server.changes().len(), 1);

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    server.set_post_status_after_change(502);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 2);

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    server.set_raw_response(200, "{}");
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("could not resolve the authenticated Jira account")
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn assign_never_looks_up_names_or_emails_and_sanitizes_control_characters() {
    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    let (fixture, module) = fixture_for(&server);
    for target in [
        "Person Name",
        "user@example.test",
        JIRA_EMAIL,
        JIRA_TOKEN,
        "",
    ] {
        let output = run(
            &fixture,
            &module,
            &server,
            "assign",
            &["--to", target, "--", "EXM-31"],
        );
        assert_eq!(output.status.code(), Some(2), "{target:?}: {output:?}");
        let combined_text = combined(&output);
        assert!(
            combined_text.contains("assignee must be a Jira accountId or self"),
            "{target:?}: {combined_text:?}"
        );
        assert!(!combined_text.contains(JIRA_EMAIL), "{target:?}: leak");
        assert!(!combined_text.contains(JIRA_TOKEN), "{target:?}: leak");
        assert!(!combined_text.contains('\u{1b}'), "{target:?}: leak");
        assert!(server.requests().is_empty(), "{target:?} sent a request");
    }
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-9", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].path.ends_with("/rest/api/3/issue/EXM-31"));
    let body: Value = serde_json::from_str(requests[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["fields"]["assignee"]["accountId"], "acct-9");

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    server.set_myself_account("acct\u{1b}[31mX");
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains('\u{1b}'), "{stdout:?}");
    assert!(stdout.contains("acct [31mX"), "{stdout:?}");

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    server.set_myself_account(JIRA_EMAIL);
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let combined_text = combined(&output);
    assert!(
        combined_text.contains("credential-like accountId"),
        "{combined_text}"
    );
    assert!(!combined_text.contains(JIRA_EMAIL), "{combined_text}");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn assign_refuses_where_kontor_governs_and_redirect_leaks_nothing() {
    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    let (fixture, module) = fixture_for(&server);
    let output = run_with(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("legacy_connector_unavailable"));
    assert!(server.requests().is_empty());
    assert!(server.changes().is_empty());

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("x").unwrap())]);
    server.set_redirect("http://127.0.0.1:9/elsewhere");
    let (fixture, module) = fixture_for(&server);
    let output = run(
        &fixture,
        &module,
        &server,
        "assign",
        &["--to", "acct-1", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let combined = combined(&output);
    assert!(!combined.contains(JIRA_EMAIL), "{combined}");
    assert!(!combined.contains(JIRA_TOKEN), "{combined}");
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        server.changes().len(),
        1,
        "one refused write, never retried"
    );
}

//! `kontor jira create`: local validation, one POST, read-back and safety.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use kontor_jira::markdown::markdown_to_adf;
use serde_json::{Value, json};
use support::*;
use write_support::*;

fn run_create(
    fixture: &Fixture,
    module: &std::path::Path,
    server: &JiraServer,
    args: &[&str],
) -> std::process::Output {
    run(fixture, module, server, "create", args)
}

fn posted_fields(server: &JiraServer) -> Value {
    let changes = server.changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let body: Value = serde_json::from_str(changes[0].body.as_deref().unwrap()).unwrap();
    body["fields"].clone()
}

#[test]
fn create_dry_run_prints_fields_and_writes_nothing() {
    let server = JiraServer::start(vec![]);
    let (fixture, module) = fixture_for(&server);
    let acceptance = body_file(&fixture, "acceptance.md", "- **AC-1** works\n");
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "feature",
            "--summary",
            "Feature summary",
            "--description",
            "Body **bold**",
            "--acceptance-criteria-file",
            &acceptance,
            "--parent",
            "exm-9",
            "--label",
            "kontor-governed",
            "--label",
            "orchestration-kontor",
            "--label",
            "Extra",
            "--product",
            " both ",
            "--service",
            " Calendar ",
            "--severity",
            "high",
            "--no-assignee",
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let fields: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(fields["project"], json!({"key": "EXM"}));
    assert_eq!(fields["customfield_10251"], json!({"id": "10459"}));
    assert_eq!(fields["summary"], "Feature summary");
    assert_eq!(
        fields["description"],
        markdown_to_adf("Body **bold**").unwrap()
    );
    assert_eq!(fields["issuetype"], json!({"name": "User Story"}));
    assert_eq!(fields["labels"], json!(["orchestration-kontor", "Extra"]));
    assert_eq!(fields["parent"], json!({"key": "EXM-9"}));
    assert_eq!(
        fields["customfield_10220"],
        markdown_to_adf("- **AC-1** works\n").unwrap()
    );
    assert_eq!(fields["customfield_10310"], json!({"id": "10396"}));
    assert_eq!(fields["customfield_10227"], json!({"id": "10300"}));
    assert!(fields.get("assignee").is_none());
    assert!(server.requests().is_empty(), "{:?}", server.requests());
    assert!(server.changes().is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("{\n  \"customfield_10220\""), "{text}");

    // Default self assignment resolves /myself by reading, never writes.
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--issue-type",
            "Epic",
            "--summary",
            "Epic summary",
            "--description",
            "D",
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let fields: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(fields["issuetype"], json!({"name": "Epic"}));
    assert_eq!(fields["assignee"], json!({"accountId": "test-account"}));
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].path.ends_with("/rest/api/3/myself"));
    assert!(server.changes().is_empty());

    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Blåbær 😀",
            "--description",
            "D",
            "--no-assignee",
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let raw = String::from_utf8(output.stdout).unwrap();
    assert!(raw.contains("Bl\\u00e5b\\u00e6r \\ud83d\\ude00"), "{raw:?}");
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed["summary"], "Blåbær 😀");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn create_posts_all_fields_once_and_confirms_readback() {
    let server = JiraServer::start(vec![]);
    let (fixture, module) = fixture_for(&server);
    let acceptance = body_file(&fixture, "acceptance.md", "- ships\n");
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "feature",
            "--summary",
            "Full issue",
            "--description",
            "First paragraph",
            "--acceptance-criteria-file",
            &acceptance,
            "--parent",
            "exm-1",
            "--label",
            "kontor-governed",
            "--label",
            "Extra",
            "--label",
            "Extra",
            "--product",
            "Both",
            "--service",
            "Shell",
            "--severity",
            "Critical",
            "--assignee",
            "acct-7",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let fields = posted_fields(&server);
    let expected = json!({
        "project": {"key": "EXM"},
        "customfield_10251": {"id": "10459"},
        "summary": "Full issue",
        "description": markdown_to_adf("First paragraph").unwrap(),
        "issuetype": {"name": "User Story"},
        "labels": ["orchestration-kontor", "Extra"],
        "parent": {"key": "EXM-1"},
        "assignee": {"accountId": "acct-7"},
        "customfield_10220": markdown_to_adf("- ships\n").unwrap(),
        "customfield_10310": {"id": "10486"},
        "customfield_10227": {"id": "10488"},
    });
    assert_eq!(fields, expected);
    let requests = server.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0].method, "POST");
    assert!(requests[0].path.ends_with("/rest/api/3/issue"));
    assert_eq!(requests[1].method, "GET");
    assert!(requests[1].path.ends_with("/rest/api/3/issue/EXM-101"));
    assert!(requests[1].query.contains("fields="), "{requests:?}");
    assert!(requests[1].query.contains("summary"));
    assert!(requests[1].query.contains("customfield_10220"));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout,
        format!("✅ Created EXM-101\nℹ {}/browse/EXM-101\n", server.url)
    );
    assert_eq!(server.changes().len(), 1);

    // Security maps to Bug plus its label and requires repro steps.
    let server = JiraServer::start(vec![]);
    let (fixture, module) = fixture_for(&server);
    let repro_file = body_file(&fixture, "repro.md", "1. open\n");
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "security",
            "--summary",
            "Security bug",
            "--description",
            "D",
            "--repro-steps-file",
            &repro_file,
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let fields = posted_fields(&server);
    assert_eq!(fields["issuetype"], json!({"name": "Bug"}));
    assert_eq!(fields["labels"], json!(["security"]));
    assert_eq!(
        fields["customfield_10225"],
        markdown_to_adf("1. open\n").unwrap()
    );
}

#[test]
fn create_refuses_every_local_error_before_posting() {
    let server = JiraServer::start(vec![]);
    let (fixture, module) = fixture_for(&server);
    let extra = body_file(&fixture, "extra.md", "x");
    let cases: Vec<(Vec<&str>, i32, &str)> = vec![
        (
            vec![
                "--type",
                "docs",
                "--issue-type",
                "Task",
                "--summary",
                "S",
                "--description",
                "D",
                "--no-assignee",
            ],
            2,
            "Pass exactly one of --type or --issue-type",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--description-file",
                extra.as_str(),
                "--no-assignee",
            ],
            2,
            "Pass exactly one of --description or --description-file",
        ),
        (
            vec!["--type", "docs", "--summary", "S", "--no-assignee"],
            2,
            "Pass exactly one of --description or --description-file",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--no-assignee",
                "--assignee",
                "acct-1",
            ],
            2,
            "Pass either --assignee or --no-assignee, not both",
        ),
        (
            vec![
                "--type",
                "not-a-type",
                "--summary",
                "S",
                "--description",
                "D",
                "--no-assignee",
            ],
            2,
            "invalid value 'not-a-type'",
        ),
        (
            vec![
                "--type",
                "feature",
                "--summary",
                "S",
                "--description",
                "D",
                "--no-assignee",
            ],
            1,
            "Acceptance Criteria is required for a User Story",
        ),
        (
            vec![
                "--type",
                "bug",
                "--summary",
                "S",
                "--description",
                "D",
                "--no-assignee",
            ],
            1,
            "Repro steps is required for a Bug",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--product",
                "Nope",
                "--no-assignee",
            ],
            1,
            "unknown Product 'Nope' — accepted: alpha web, both, shared",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--service",
                "bogus",
                "--no-assignee",
            ],
            1,
            "unknown Service name 'bogus' — accepted: calendar, shell",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--severity",
                "bogus",
                "--no-assignee",
            ],
            1,
            "unknown Severity 'bogus' — accepted: critical, high, low, medium",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "![img](x.png)",
                "--no-assignee",
            ],
            1,
            "Description: line 1: images",
        ),
        (
            vec![
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--acceptance-criteria-file",
                "/definitely/missing/file.md",
                "--no-assignee",
            ],
            2,
            "acceptance criteria file does not exist or is not a file",
        ),
    ];
    for (args, code, needle) in cases {
        let output = run_create(&fixture, &module, &server, &args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        let combined_text = combined(&output);
        assert!(
            combined_text.contains(needle),
            "{args:?}: {combined_text:?}"
        );
        assert!(server.changes().is_empty(), "{args:?} wrote");
    }
    assert!(server.requests().is_empty());
    for target in ["Person Name", JIRA_EMAIL, JIRA_TOKEN] {
        let output = run_create(
            &fixture,
            &module,
            &server,
            &[
                "--type",
                "docs",
                "--summary",
                "S",
                "--description",
                "D",
                "--assignee",
                target,
                "--dry-run",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{target:?}: {output:?}");
        let combined_text = combined(&output);
        assert!(
            combined_text.contains("assignee must be a Jira accountId or self"),
            "{target:?}: {combined_text:?}"
        );
        assert!(!combined_text.contains(JIRA_EMAIL), "{target:?}: leak");
        assert!(!combined_text.contains(JIRA_TOKEN), "{target:?}: leak");
    }
    assert!(server.requests().is_empty());

    // Without a mapping in tracker/jira.yml the error names what is declared.
    let tracker = fixture.config.join("tracker/jira.yml");
    let original = std::fs::read_to_string(&tracker).unwrap();
    let trimmed = original.replace("  docs: {name: Task}\n", "");
    assert_ne!(original, trimmed);
    std::fs::write(&tracker, trimmed).unwrap();
    let output = run_create(
        &fixture,
        &module,
        &server,
        &["--type", "docs", "--summary", "S", "--description", "D"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown --type 'docs': tracker/jira.yml declares no issue type mapping"),
        "{stderr}"
    );
    assert!(stderr.contains("bug, chore, feature"), "{stderr}");
    std::fs::write(&tracker, original).unwrap();
    assert!(server.changes().is_empty());
}

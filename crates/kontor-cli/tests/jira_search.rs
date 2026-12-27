//! `kontor jira search`: exact JSON, selection, pagination and bounded safety.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};
use support::*;

fn with_status(mut issue: Value, name: &str, category: &str) -> Value {
    issue["fields"]["status"] = json!({
        "name": name,
        "statusCategory": {"key": category.to_lowercase(), "name": category}
    });
    issue
}

fn with_parent(
    mut issue: Value,
    key: &str,
    summary: &str,
    status_name: &str,
    category: &str,
) -> Value {
    issue["fields"]["parent"] = json!({
        "key": key,
        "fields": {
            "summary": summary,
            "status": {
                "name": status_name,
                "statusCategory": {"key": category.to_lowercase(), "name": category}
            }
        }
    });
    issue
}

fn run_jira(fixture: &Fixture, module: &Path, server: &JiraServer, args: &[&str]) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, &server.url);
    command.arg("jira");
    command.arg("search");
    command.arg("--config-dir");
    command.arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

fn corpus() -> Vec<Value> {
    let child = with_parent(
        jira_issue(
            101,
            "EXM-101",
            "Bug",
            "Billing bug",
            "2026-01-02T00:00:00.000+0000",
            &[],
        ),
        "EXM-100",
        "Billing parent",
        "Done",
        "Done",
    );
    let epic = jira_issue(
        102,
        "EXM-102",
        "Epic",
        "Billing epic",
        "2026-01-03T00:00:00.000+0100",
        &[],
    );
    let blocked = with_parent(
        jira_issue(
            103,
            "EXM-103",
            "Bug",
            "Billing child",
            "2026-01-04T00:00:00.000+0000",
            &[],
        ),
        "EXM-105",
        "Active parent",
        "In Progress",
        "In Progress",
    );
    let done = with_status(
        jira_issue(
            104,
            "EXM-104",
            "Bug",
            "Done bug",
            "2026-01-05T00:00:00.000+0000",
            &[],
        ),
        "Done",
        "Done",
    );
    vec![child, epic, blocked, done]
}

fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    (fixture, module)
}

#[test]
fn search_prints_one_exact_json_object_with_the_picker_shape() {
    let server = JiraServer::start(corpus());
    let (fixture, module) = fixture_for(&server);
    let output = run_jira(&fixture, &module, &server, &[]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let expected = concat!(
        "{\"issues\": [",
        "{\"id\": \"102\", \"key\": \"EXM-102\", \"summary\": \"Billing epic\", ",
        "\"created\": \"2026-01-03T00:00:00.000+0100\", \"type\": \"Epic\", ",
        "\"epic\": true, \"status\": \"Open\", \"statusCategory\": \"To Do\", ",
        "\"open\": true, \"parent\": null}, ",
        "{\"id\": \"101\", \"key\": \"EXM-101\", \"summary\": \"Billing bug\", ",
        "\"created\": \"2026-01-02T00:00:00.000+0000\", \"type\": \"Bug\", ",
        "\"epic\": false, \"status\": \"Open\", \"statusCategory\": \"To Do\", ",
        "\"open\": true, \"parent\": {\"key\": \"EXM-100\", \"summary\": \"Billing parent\", ",
        "\"statusCategory\": \"Done\", \"open\": false}}",
        "], \"hasMore\": false}\n"
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].jql.as_deref(),
        Some("project = EXM AND statusCategory != Done ORDER BY created DESC, key ASC")
    );
    assert!(requests[0].query.contains("maxResults=51"));
    assert!(
        requests[0]
            .query
            .contains("fields=summary%2Cissuetype%2Cstatus%2Cparent%2Ccreated")
    );
    assert!(server.changes().is_empty(), "search must never write");
}

#[test]
fn search_applies_class_done_limit_key_and_word_filters() {
    let server = JiraServer::start(corpus());
    let (fixture, module) = fixture_for(&server);

    let output = run_jira(&fixture, &module, &server, &["--all"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("{\"issues\": [{\"id\": \"104\""), "{text}");
    assert!(text.contains("\"key\": \"EXM-102\""), "{text}");
    assert!(text.contains("\"key\": \"EXM-101\""), "{text}");
    assert!(!text.contains("EXM-103"), "{text}");

    let output = run_jira(&fixture, &module, &server, &["--class", "epic"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("EXM-102"), "{text}");
    assert!(!text.contains("EXM-101"), "{text}");
    assert!(!text.contains("EXM-104"), "{text}");
    let last = server.requests().pop().unwrap();
    assert_eq!(
        last.jql.as_deref(),
        Some(
            "project = EXM AND statusCategory != Done AND issuetype = Epic ORDER BY created DESC, key ASC"
        )
    );

    let output = run_jira(&fixture, &module, &server, &["--class", "non-epic"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("EXM-101"), "{text}");
    assert!(!text.contains("EXM-102"), "{text}");
    assert!(!text.contains("EXM-103"), "{text}");

    let output = run_jira(&fixture, &module, &server, &["--limit", "1"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("EXM-102"), "{text}");
    assert!(!text.contains("EXM-101"), "{text}");
    assert!(text.ends_with("\"hasMore\": true}\n"), "{text}");

    let output = run_jira(&fixture, &module, &server, &["--query", "exm-102"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("EXM-102"), "{text}");
    assert!(!text.contains("EXM-101"), "{text}");
    let last = server.requests().pop().unwrap();
    assert_eq!(
        last.jql.as_deref(),
        Some(
            "project = EXM AND statusCategory != Done AND key = \"EXM-102\" ORDER BY created DESC, key ASC"
        )
    );

    let output = run_jira(&fixture, &module, &server, &["-q", "billing bug"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("EXM-101"), "{text}");
    assert!(!text.contains("EXM-102"), "{text}");
    let last = server.requests().pop().unwrap();
    assert_eq!(
        last.jql.as_deref(),
        Some(
            "project = EXM AND statusCategory != Done AND summary ~ \"billing*\" AND summary ~ \"bug*\" ORDER BY created DESC, key ASC"
        )
    );

    let before = server.requests().len();
    let output = run_jira(&fixture, &module, &server, &["--query", "---"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "{\"issues\": [], \"hasMore\": false}\n"
    );
    assert_eq!(server.requests().len(), before, "no-match sends no request");

    let output = run_jira(&fixture, &module, &server, &["--query", "   "]);
    assert_eq!(output.status.code(), Some(0));
    assert!(server.requests().len() > before);
    let last = server.requests().pop().unwrap();
    assert_eq!(
        last.jql.as_deref(),
        Some("project = EXM AND statusCategory != Done ORDER BY created DESC, key ASC")
    );
}

#[test]
fn search_order_dedup_and_precise_timestamp_handling() {
    let same_time_a = jira_issue(
        1,
        "EXM-2",
        "Bug",
        "Same time",
        "2026-02-01T10:00:00.000+0000",
        &[],
    );
    let same_time_b = jira_issue(
        2,
        "EXM-1",
        "Bug",
        "Same time",
        "2026-02-01T12:00:00.000+0200",
        &[],
    );
    let duplicate = jira_issue(
        1,
        "EXM-2",
        "Bug",
        "Same time",
        "2026-02-01T10:00:00.000+0000",
        &[],
    );
    let server = JiraServer::start(vec![same_time_a, same_time_b, duplicate]);
    let (fixture, module) = fixture_for(&server);
    let output = run_jira(&fixture, &module, &server, &[]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.matches("\"id\": \"1\"").count(), 1, "{text}");
    let first = text.find("EXM-1").unwrap();
    let second = text.find("EXM-2").unwrap();
    assert!(
        first < second,
        "same instant ordered by key ascending: {text}"
    );
}

#[test]
fn search_follows_pagination_tokens_until_last_page_or_limit() {
    let page1 = json!({
        "issues": [jira_issue(1, "EXM-1", "Bug", "Billing old", "2026-01-01T00:00:00.000Z", &[])],
        "nextPageToken": "next-1",
        "isLast": false
    });
    let page2 = json!({
        "issues": [jira_issue(2, "EXM-2", "Bug", "Billing new", "2026-01-02T00:00:00.000Z", &[])],
        "isLast": true
    });
    let server = JiraServer::start(Vec::new());
    server.set_search_pages(vec![page1.clone(), page2.clone()]);
    let (fixture, module) = fixture_for(&server);
    let output = run_jira(&fixture, &module, &server, &["--query", "billing"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.find("EXM-2").unwrap() < text.find("EXM-1").unwrap());
    assert!(text.ends_with("\"hasMore\": false}\n"));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(!requests[0].query.contains("nextPageToken"));
    assert!(requests[1].query.contains("nextPageToken=next-1"));
    server.set_search_pages(vec![
        json!({"issues": [], "nextPageToken": "empty-next", "isLast": false}),
        page2.clone(),
    ]);
    let output = run_jira(&fixture, &module, &server, &[]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8(output.stdout).unwrap().contains("EXM-2"));

    server.set_search_pages(vec![page1, page2]);
    let before = server.requests().len();
    let output = run_jira(&fixture, &module, &server, &["--limit", "1"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("EXM-2") && !text.contains("EXM-1"), "{text}");
    assert!(text.ends_with("\"hasMore\": true}\n"), "{text}");
    let requests = server.requests();
    assert_eq!(requests.len(), before + 2);
    assert!(
        requests[before..]
            .iter()
            .all(|request| request.query.contains("maxResults=50"))
    );

    server.set_search_pages(vec![
        json!({
            "issues": [
                jira_issue(1, "EXM-1", "Bug", "One", "2026-01-01T00:00:00.000Z", &[]),
                jira_issue(2, "EXM-2", "Bug", "Two", "2026-01-02T00:00:00.000Z", &[])
            ],
            "nextPageToken": "unused",
            "isLast": false
        }),
        json!({"issues": [], "isLast": true}),
    ]);
    let before = server.requests().len();
    let output = run_jira(&fixture, &module, &server, &["--limit", "1"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(server.requests().len(), before + 1);
}

#[test]
fn search_reports_schema_mismatch_and_continuation_faults() {
    let server = JiraServer::start(Vec::new());
    let (fixture, module) = fixture_for(&server);
    let cases: Vec<(Vec<Value>, &str)> = vec![
        (
            vec![
                json!({"issues": [], "nextPageToken": "again", "isLast": false}),
                json!({"issues": [], "nextPageToken": "again", "isLast": false}),
            ],
            "invalid response: Jira search repeated a continuation token",
        ),
        (
            vec![json!({"issues": [], "isLast": false})],
            "schema mismatch: Jira search ended without a continuation token or isLast",
        ),
        (
            vec![json!([])],
            "schema mismatch: Jira search payload was not a JSON object",
        ),
        (
            vec![json!({"issues": {}})],
            "schema mismatch: Jira search response had no issues list",
        ),
        (
            vec![json!({"issues": [], "nextPageToken": 7})],
            "schema mismatch: Jira search continuation token was not text",
        ),
        (
            vec![json!({"issues": [], "isLast": "yes"})],
            "schema mismatch: Jira search isLast flag was not a boolean",
        ),
        (
            vec![json!({"issues": [{"id": "1"}], "isLast": true})],
            "schema mismatch: Jira search returned an invalid issue: issue 0 has no string key",
        ),
        (
            vec![
                json!({"issues": [{"key": "EXM-1", "id": "1", "fields": {"summary": "x", "issuetype": {"name": "Bug"}, "status": {"name": "Open", "statusCategory": {"name": "To Do"}}, "created": "2026-01-01T00:00:00"}}], "isLast": true}),
            ],
            "schema mismatch: Jira search returned an invalid issue: issue EXM-1 has a created timestamp without a timezone",
        ),
        (
            vec![
                json!({"issues": [{"key": "EXM-1", "id": "1", "fields": {"summary": "x", "issuetype": {"name": "Bug"}, "status": {"name": "Open", "statusCategory": {"name": "To Do"}}, "created": "not-a-date"}}], "isLast": true}),
            ],
            "schema mismatch: Jira search returned an invalid issue: issue EXM-1 has an invalid created timestamp",
        ),
        (
            vec![
                json!({"issues": [{"key": "EXM-1", "id": "1", "fields": {"summary": "x", "issuetype": {"name": "Bug"}, "status": {"name": "Open", "statusCategory": {"name": "To Do"}}, "created": "2026-01-01T00:00:00Z", "parent": {"key": "EXM-0"}}}], "isLast": true}),
            ],
            "schema mismatch: Jira search returned an invalid issue: issue EXM-1 has malformed parent fields",
        ),
    ];
    for (pages, expected) in cases {
        server.set_search_pages(pages);
        let output = run_jira(&fixture, &module, &server, &[]);
        assert_eq!(output.status.code(), Some(1), "{expected}: {output:?}");
        assert!(output.stdout.is_empty(), "{expected}: {:?}", output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("Jira search failed ({expected})")),
            "expected {expected:?} in {stderr:?}"
        );
    }
    assert!(server.changes().is_empty());
}

#[test]
fn search_failure_output_is_safe_and_never_contains_the_login() {
    let server = JiraServer::start(corpus());
    let (fixture, module) = fixture_for(&server);

    for status in [401u16, 403, 404, 429, 500] {
        server.set_status(status);
        let output = run_jira(&fixture, &module, &server, &[]);
        assert_eq!(output.status.code(), Some(1), "status {status}");
        assert!(output.stdout.is_empty(), "status {status}");
        let combined = combined(&output);
        assert!(
            combined.contains(&format!(
                "Jira search failed (http {status}: Jira rejected the search request)"
            )),
            "status {status}: {combined:?}"
        );
        assert!(!combined.contains(JIRA_EMAIL), "{combined:?}");
        assert!(!combined.contains(JIRA_TOKEN), "{combined:?}");
    }
    server.set_status(0);

    server.set_raw_response(200, "not json");
    let output = run_jira(&fixture, &module, &server, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Jira search failed (invalid response: Jira returned non-JSON payload)"),
        "{output:?}"
    );

    let other = JiraServer::start(corpus());
    server.set_redirect(&format!("{}/stolen", other.url));
    let before_other = other.requests().len();
    let output = run_jira(&fixture, &module, &server, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(other.requests().len(), before_other);
    let combined = combined(&output);
    assert!(!combined.contains(JIRA_EMAIL) && !combined.contains(JIRA_TOKEN));
    server.set_redirect("");
}

#[test]
fn search_keeps_json_raw_and_redacts_echoed_tokens_but_keeps_user() {
    let server = JiraServer::start(vec![
        jira_issue(
            1,
            "EXM-1",
            "Bug",
            "Line1\nLine2\u{1b}[31m",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            2,
            "EXM-2",
            "Bug",
            &format!("echo {JIRA_EMAIL} and {JIRA_TOKEN}"),
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
    ]);
    let (fixture, module) = fixture_for(&server);
    let output = run_jira(&fixture, &module, &server, &[]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("\"summary\": \"Line1\\nLine2\\u001b[31m\""),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "\"summary\": \"echo {JIRA_EMAIL} and [redacted]\""
        )),
        "{text}"
    );
    assert!(text.contains(JIRA_EMAIL), "{text}");
    assert!(!text.contains(JIRA_TOKEN), "{text}");
}

#[test]
fn search_requires_configuration_and_credentials_without_echo() {
    let server = JiraServer::start(corpus());
    let (fixture, module) = fixture_for(&server);
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.args(["jira", "search", "--config-dir"]);
    command.arg(fixture.temp.path().join("missing"));
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!combined(&output).contains(JIRA_TOKEN));

    let mut command = fixture.command(&module);
    command.env("JIRA_EMAIL", JIRA_EMAIL);
    command.env_remove("JIRA_API_TOKEN");
    command.args(["jira", "search", "--config-dir"]);
    command.arg(&fixture.config);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Jira search failed"), "{stderr}");
    assert!(!combined(&output).contains(JIRA_EMAIL));
    assert_eq!(server.requests().len(), 0);
}

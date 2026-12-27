//! Search HTTP/validation reasons and casefolded summary filtering.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::process::Output;

use serde_json::json;
use support::*;

fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    (fixture, module)
}

fn run_search(
    fixture: &Fixture,
    module: &std::path::Path,
    server: &JiraServer,
    args: &[&str],
) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, &server.url);
    command.arg("jira").arg("search");
    command.arg("--config-dir").arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

#[test]
fn search_unmapped_http_status_uses_the_http_number() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Billing bug",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let (fixture, module) = fixture_for(&server);
    for status in [408u16, 409, 422] {
        server.set_status(status);
        let output = run_search(&fixture, &module, &server, &[]);
        assert_eq!(output.status.code(), Some(1), "{status}: {output:?}");
        assert!(output.stdout.is_empty(), "{status}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!(
                "Jira search failed (http {status}: Jira rejected the search request)"
            )),
            "{status}: {stderr:?}"
        );
        assert!(!stderr.contains("network error"), "{status}: {stderr:?}");
    }
    server.set_status(0);
}

#[test]
fn search_too_long_query_is_an_invalid_request_without_a_request() {
    let server = JiraServer::start(Vec::new());
    let (fixture, module) = fixture_for(&server);
    let long = "a".repeat(3000);
    let output = run_search(&fixture, &module, &server, &["--query", &long]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Jira search failed (invalid request: the search JQL is empty, oversized or contains a control character)"),
        "{stderr:?}"
    );
    assert!(!stderr.contains("missing configuration"), "{stderr:?}");
    assert!(server.requests().is_empty());
}

#[test]
fn search_summary_filter_matches_sharp_s_as_double_s() {
    let server = JiraServer::start(Vec::new());
    let page = json!({
        "issues": [jira_issue(
            1,
            "EXM-1",
            "Bug",
            "Große Straẞe",
            "2026-01-01T00:00:00.000Z",
            &[]
        )],
        "isLast": true
    });
    let (fixture, module) = fixture_for(&server);
    for query in ["strasse", "grosse", "GROSSE STRASSE"] {
        server.set_search_pages(vec![page.clone()]);
        let output = run_search(&fixture, &module, &server, &["--query", query]);
        assert_eq!(output.status.code(), Some(0), "{query}: {output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("EXM-1"), "{query}: {stdout:?}");
        assert!(stdout.contains("Große Straẞe"), "{query}: {stdout:?}");
    }
}

//! `kontor jira describe`: guarded replacement, hashes, read-back and safety.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use kontor_jira::markdown::{canonical_adf_hash, markdown_to_adf};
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
fn describe_dry_run_prints_exact_json_and_writes_nothing() {
    let old = markdown_to_adf("old body").unwrap();
    let new = markdown_to_adf("new body").unwrap();
    let server = JiraServer::start(vec![description_issue(old.clone())]);
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "new.md", "new body");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &file, "--dry-run", "--", "exm-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    let keys: Vec<&str> = document
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "changed",
            "currentAdf",
            "currentHash",
            "issueKey",
            "newAdf",
            "newHash"
        ]
    );
    assert_eq!(document["issueKey"], "EXM-31");
    assert_eq!(document["changed"], true);
    assert_eq!(document["currentAdf"], old);
    assert_eq!(document["newAdf"], new);
    assert_eq!(document["currentHash"], canonical_adf_hash(&old));
    assert_eq!(document["newHash"], canonical_adf_hash(&new));
    assert!(server.changes().is_empty());
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].path.ends_with("/rest/api/3/issue/EXM-31"));
    assert!(requests[0].query.contains("fields=description"));
}

#[test]
fn describe_refuses_empty_missing_hash_stale_and_unchanged_noop() {
    let old = markdown_to_adf("same body").unwrap();
    let server = JiraServer::start(vec![description_issue(old.clone())]);
    let (fixture, module) = fixture_for(&server);

    let empty = body_file(&fixture, "empty.md", "  \n\t\n");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &empty, "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(server.requests().is_empty());

    let same = body_file(&fixture, "same.md", "same body\n");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &same, "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("--expect-hash is required"));

    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &[
            "--description-file",
            &same,
            "--expect-hash",
            "deadbeef",
            "--",
            "EXM-31",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("baseline changed"), "{stderr}");
    assert!(server.changes().is_empty());

    let hash = canonical_adf_hash(&markdown_to_adf("same body\n").unwrap());
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &[
            "--description-file",
            &same,
            "--expect-hash",
            &hash,
            "--",
            "EXM-31",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "✅ EXM-31 description unchanged (verified no-op)\n"
    );
    assert_eq!(
        server.requests().len(),
        3,
        "only the earlier two GETs (missing hash and stale baseline) and this GET"
    );
    assert!(server.changes().is_empty());
}

#[test]
fn describe_writes_once_and_confirms_readback() {
    let old = markdown_to_adf("old body").unwrap();
    let server = JiraServer::start(vec![description_issue(old.clone())]);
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
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "✅ EXM-31 description updated and read back\n"
    );
    let changes = server.changes();
    assert_eq!(changes.len(), 1);
    let body: Value = serde_json::from_str(changes[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(
        body["fields"]["description"],
        markdown_to_adf("new body\n").unwrap()
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[1].method, "PUT");
    assert_eq!(requests[2].method, "GET");
    assert!(requests[2].query.contains("fields=description"));
}

#[test]
fn describe_unconfirmed_readback_and_local_id_are_unverified() {
    let old = markdown_to_adf("old body").unwrap();
    let server = JiraServer::start(vec![description_issue(old.clone())]);
    server.set_apply_changes(false);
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
    assert!(stderr.contains("description not confirmed"), "{stderr}");
    assert!(stderr.contains("unverified"), "{stderr}");
    assert_eq!(server.changes().len(), 1);

    let mut with_local_id = markdown_to_adf("same body").unwrap();
    with_local_id["content"][0]["localId"] = json!("jira-added");
    let server = JiraServer::start(vec![description_issue(with_local_id.clone())]);
    let (fixture, module) = fixture_for(&server);
    let same = body_file(&fixture, "same.md", "same body");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &same, "--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["changed"], true);
    assert_eq!(document["currentHash"], canonical_adf_hash(&with_local_id));
    assert_eq!(
        document["newHash"],
        canonical_adf_hash(&markdown_to_adf("same body").unwrap())
    );
}

#[test]
fn describe_lost_answer_reads_back_and_never_puts_twice() {
    let old = markdown_to_adf("old body").unwrap();
    let server = JiraServer::start(vec![description_issue(old.clone())]);
    server.set_post_status_after_change(502);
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
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 3);

    let server = JiraServer::start(vec![description_issue(old.clone())]);
    server.set_apply_changes(false);
    server.set_post_status_after_change(502);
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
    assert!(stderr.contains("unverified"), "{stderr}");
    assert!(stderr.contains("write answer was unclear"), "{stderr}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn describe_refuses_where_kontor_governs_but_dry_run_still_reads() {
    let old = markdown_to_adf("old body").unwrap();
    let server = JiraServer::start(vec![description_issue(old.clone())]);
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "new.md", "new body\n");
    let hash = canonical_adf_hash(&old);
    let output = run_with(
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
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("legacy_connector_unavailable"), "{stderr}");
    assert!(server.requests().is_empty());
    assert!(server.changes().is_empty());

    let output = run_with(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &file, "--dry-run", "--", "EXM-31"],
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(server.changes().len(), 0);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn describe_markdown_errors_name_field_and_line() {
    let old = markdown_to_adf("old body").unwrap();
    let server = JiraServer::start(vec![description_issue(old)]);
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "bad.md", "ok\n\n![img](x.png)\n");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &file, "--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Description: line 3: images"), "{stderr}");
    assert!(server.changes().is_empty());
}

#[test]
fn describe_escapes_control_characters_in_json_and_redirect_leaks_nothing() {
    let control = json!({
        "type": "doc",
        "version": 1,
        "content": [{"type": "paragraph", "content": [{"type": "text", "text": "a\u{1b}[31mred\u{7}"}]}]
    });
    let server = JiraServer::start(vec![description_issue(control)]);
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "new.md", "new\n");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &file, "--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let raw = String::from_utf8(output.stdout).unwrap();
    assert!(!raw.contains('\u{1b}'));
    assert!(!raw.contains('\u{7}'));
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        parsed["currentAdf"]["content"][0]["content"][0]["text"],
        "a\u{1b}[31mred\u{7}"
    );

    let server = JiraServer::start(vec![description_issue(markdown_to_adf("old").unwrap())]);
    server.set_redirect("http://127.0.0.1:9/elsewhere");
    let (fixture, module) = fixture_for(&server);
    let file = body_file(&fixture, "new.md", "new\n");
    let output = run(
        &fixture,
        &module,
        &server,
        "describe",
        &["--description-file", &file, "--dry-run", "--", "EXM-31"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let combined = combined(&output);
    assert!(!combined.contains(JIRA_EMAIL), "{combined}");
    assert!(!combined.contains(JIRA_TOKEN), "{combined}");
    assert_eq!(server.requests().len(), 1);
}

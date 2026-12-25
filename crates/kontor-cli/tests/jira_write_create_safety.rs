//! `kontor jira create` safety: unclear answers, read-back, governance and interrupts.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use std::time::{Duration, Instant};

use serde_json::Value;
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
fn create_unclear_answer_reports_may_exist_and_never_posts_twice() {
    let server = JiraServer::start(vec![]);
    server.set_post_status_after_change(502);
    let (fixture, module) = fixture_for(&server);
    let summary = format!("Needle {JIRA_EMAIL} \u{1b}[31m {JIRA_TOKEN}");
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            &summary,
            "--description",
            "D",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Jira issue create failed (502)"),
        "{stderr}"
    );
    assert!(!stderr.contains(JIRA_EMAIL), "{stderr}");
    assert!(!stderr.contains(JIRA_TOKEN), "{stderr}");
    let combined_text = combined(&output);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("The issue may exist; check with: kontor jira search --query"),
        "{stdout}"
    );
    assert!(stdout.contains("[redacted]"), "{stdout}");
    assert!(
        stdout.contains(&format!("Configured tracker: {}", server.url)),
        "{stdout}"
    );
    assert!(!stdout.contains('\u{1b}'), "{stdout:?}");
    assert!(!stdout.contains(JIRA_EMAIL), "{stdout}");
    assert!(!stdout.contains(JIRA_TOKEN), "{stdout}");
    assert_eq!(server.changes().len(), 1, "one POST only");
    assert_eq!(server.requests().len(), 1, "no readback without a key");
    assert!(!combined_text.contains(JIRA_EMAIL));
    assert!(!combined_text.contains(JIRA_TOKEN));

    // A malformed 2xx answer after saving also leaves the result unknown.
    let server = JiraServer::start(vec![]);
    server.set_raw_response(201, "{not json");
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Maybe",
            "--description",
            "D",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(combined(&output).contains("The issue may exist"));
    assert_eq!(server.changes().len(), 1);

    // A clear 4xx rejection does not repeat the POST and leaks no login.
    let server = JiraServer::start(vec![]);
    server.set_post_status(400);
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Rejected",
            "--description",
            "D",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 1);
    let combined_text = combined(&output);
    assert!(combined_text.contains("(400)"), "{combined_text}");
    assert!(!combined_text.contains(JIRA_EMAIL));
    assert!(!combined_text.contains(JIRA_TOKEN));
}

#[test]
fn create_readback_mismatch_and_failed_readback_warn_but_succeed() {
    let server = JiraServer::start(vec![]);
    server.set_tamper_create(true);
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Honest summary",
            "--description",
            "D",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("⚠"), "{stderr}");
    assert!(stderr.contains("summary"), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout,
        format!("✅ Created EXM-101\nℹ {}/browse/EXM-101\n", server.url)
    );
    assert!(!stdout.contains("may exist"), "{stdout}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 2);

    let server = JiraServer::start(vec![]);
    server.set_apply_changes(false);
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Not stored",
            "--description",
            "D",
            "--no-assignee",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("⚠"), "{stderr}");
    assert!(stderr.contains("could not verify fields"), "{stderr}");
    for field in ["summary", "issuetype", "description", "customfield_10251"] {
        assert!(stderr.contains(field), "{field}: {stderr}");
    }
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout,
        format!("✅ Created EXM-101\nℹ {}/browse/EXM-101\n", server.url)
    );
    assert!(!stdout.contains("may exist"), "{stdout}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn create_self_failure_warns_then_creates_unassigned() {
    let server = JiraServer::start(vec![]);
    server.set_myself_account("");
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Self fallback",
            "--description",
            "D",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(
            "⚠ could not resolve the authenticated Jira account (schema mismatch: Jira /myself payload carried no accountId); creating unassigned"
        ),
        "{stdout}"
    );
    assert!(stdout.contains("✅ Created EXM-101"), "{stdout}");
    let fields = posted_fields(&server);
    assert!(fields.get("assignee").is_none());
    assert_eq!(server.requests().len(), 3);
    assert!(server.requests()[0].path.ends_with("/rest/api/3/myself"));

    let server = JiraServer::start(vec![]);
    server.set_myself_account(JIRA_EMAIL);
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Credential-like self",
            "--description",
            "D",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let combined_text = combined(&output);
    assert!(
        combined_text.contains("credential-like accountId"),
        "{combined_text}"
    );
    assert!(!combined_text.contains(JIRA_EMAIL), "{combined_text}");
    let fields = posted_fields(&server);
    assert!(fields.get("assignee").is_none());
}

#[test]
fn create_refuses_governed_work_allows_dry_run_and_refuses_escaped_config() {
    let server = JiraServer::start(vec![]);
    let (fixture, module) = fixture_for(&server);
    let args = [
        "--type",
        "docs",
        "--summary",
        "S",
        "--description",
        "D",
        "--no-assignee",
    ];
    let output = run_with(
        &fixture,
        &module,
        &server,
        "create",
        &args,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "❌ Jira create failed: legacy_connector_unavailable\n"
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("direct Jira writes moved to Kontor"));
    assert!(server.requests().is_empty());

    let mut dry = args.to_vec();
    dry.push("--dry-run");
    let output = run_with(
        &fixture,
        &module,
        &server,
        "create",
        &dry,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(server.changes().is_empty());
    assert!(server.requests().is_empty());

    let output = run_with(
        &fixture,
        &module,
        &server,
        "create",
        &args,
        &[("KONTOR_AUTH", "seat-token")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(server.requests().is_empty());

    let output = run_with(
        &fixture,
        &module,
        &server,
        "create",
        &args,
        &[("EXM_ORCHESTRATION_SURFACE", "weird")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("EXM_ORCHESTRATION_SURFACE=weird"));
    assert!(server.requests().is_empty());

    let tracker = fixture.config.join("tracker/jira.yml");
    let original = std::fs::read_to_string(&tracker).unwrap();
    let outside = fixture.config.parent().unwrap().join("outside.yml");
    std::fs::copy(fixture.config.join("tracker/ticket-fields.yml"), &outside).unwrap();
    let escaped = original.replace("path: tracker/ticket-fields.yml", "path: ../outside.yml");
    assert_ne!(original, escaped);
    std::fs::write(&tracker, escaped).unwrap();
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
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("project config reference contains '..'"),
        "{stderr}"
    );
    let absolute = original.replace("path: tracker/ticket-fields.yml", "path: /etc/passwd");
    std::fs::write(&tracker, absolute).unwrap();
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
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("must be relative"));
    let link = fixture.config.join("tracker/fields-link.yml");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let linked = original.replace(
        "path: tracker/ticket-fields.yml",
        "path: tracker/fields-link.yml",
    );
    std::fs::write(&tracker, linked).unwrap();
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
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("escapes selected folder"),
        "{output:?}"
    );
    std::fs::write(&tracker, original).unwrap();
    assert!(server.changes().is_empty());
}

#[test]
fn create_refuses_redirect_and_interrupts_after_post() {
    let server = JiraServer::start(vec![]);
    server.set_redirect("http://127.0.0.1:9/elsewhere");
    let (fixture, module) = fixture_for(&server);
    let output = run_create(
        &fixture,
        &module,
        &server,
        &[
            "--type",
            "docs",
            "--summary",
            "Redirected",
            "--description",
            "D",
            "--assignee",
            "acct-1",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 1);
    let combined_text = combined(&output);
    assert!(!combined_text.contains(JIRA_EMAIL), "{combined_text}");
    assert!(!combined_text.contains(JIRA_TOKEN), "{combined_text}");

    let server = JiraServer::start(vec![]);
    server.set_apply_delay(Duration::from_secs(30));
    let (fixture, module) = fixture_for(&server);
    let stdout_path = fixture.temp.path().join("create-out");
    let stderr_path = fixture.temp.path().join("create-err");
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.args(["jira", "create", "--config-dir"]);
    command.arg(&fixture.config);
    command.args([
        "--type",
        "docs",
        "--summary",
        "Slow issue",
        "--description",
        "D",
        "--no-assignee",
    ]);
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for(|| !server.changes().is_empty(), "create POST");
    let started = Instant::now();
    send_int(child.id());
    let status = wait_for_child(&mut child);
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    let stderr = std::fs::read_to_string(&stderr_path).unwrap();
    assert!(
        stderr.contains("Jira create interrupted after the request was sent"),
        "{stderr}"
    );
    let stdout = std::fs::read_to_string(&stdout_path).unwrap();
    assert!(stdout.contains("The issue may exist"), "{stdout}");
    assert!(
        stdout.contains("kontor jira search --query \"Slow issue\""),
        "{stdout}"
    );
    assert_eq!(
        server.changes().len(),
        1,
        "Ctrl+C must not send a second POST"
    );
    assert_eq!(server.requests().len(), 1);
}

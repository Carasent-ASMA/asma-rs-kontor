//! Ticket-keyed generated commit subjects and Jira issue-type reads.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;
use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn issue(key: &str, issue_type: &str) -> Value {
    jira_issue(
        1,
        key,
        issue_type,
        "Issue summary",
        "2026-01-01T00:00:00.000Z",
        &[],
    )
}

fn run_with_jira(
    fixture: &Fixture,
    module: &Path,
    server: &JiraServer,
    args: &[&str],
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut command = auto_commit_command(fixture, module, args, envs);
    fixture.with_jira(&mut command, &server.url);
    command.output().unwrap()
}

fn plain_jira_command(
    fixture: &Fixture,
    module: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Command {
    auto_commit_command(fixture, module, args, envs)
}

fn jira_warning_lines<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let needle = format!("Jira issue type for {key} unavailable");
    text.lines().filter(|line| line.contains(&needle)).collect()
}

fn write_tooling(
    fixture: &Fixture,
    commit_types: &str,
    subject_max_length: u32,
    ai_subject_max_length: u32,
) {
    fs::create_dir_all(fixture.config.join("orchestration")).unwrap();
    fs::write(
        fixture.config.join("orchestration/tooling.yml"),
        format!(
            "schema_version: 1\ngit:\n  commit_types: [{commit_types}]\n  subject_max_length: {subject_max_length}\n  ai_subject_max_length: {ai_subject_max_length}\n  hook_subject_max_length: 78\n  summary_initial: uppercase_ascii\n"
        ),
    )
    .unwrap();
}

fn wait_for_requests(server: &JiraServer, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if server.requests().len() >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {count} Jira requests");
}

#[test]
fn jira_is_asked_once_only_for_generated_messages_on_keyed_branches() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");

    staged(&module, "first\n");
    let heuristic = run_with_jira(
        &fixture,
        &module,
        &server,
        &["--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&heuristic);
    assert_eq!(heuristic.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "chore: Update one module");
    assert!(
        server.requests().is_empty(),
        "keyless branch asked Jira: {:?}",
        server.requests()
    );
    assert!(jira_warning_lines(&text, "EXM-12").is_empty(), "{text}");

    feature(&module, "feat/EXM-12-manual");
    staged(&module, "manual\n");
    let manual = run_with_jira(
        &fixture,
        &module,
        &server,
        &["-m", "feat: Manual message"],
        &[],
    );
    let text = combined(&manual);
    assert_eq!(manual.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "feat: Manual message");
    assert!(
        server.requests().is_empty(),
        "-m asked Jira: {:?}",
        server.requests()
    );

    feature(&module, "feat/EXM-12-generated");
    staged(&module, "generated\n");
    let generated = run_with_jira(
        &fixture,
        &module,
        &server,
        &["--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&generated);
    assert_eq!(generated.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "fix: EXM-12 Update one module");
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "one Jira read per generated message");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/rest/api/3/issue/EXM-12");
}

#[test]
fn service_answer_without_branch_key_is_unchanged_and_skips_jira() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    staged(&module, "service\n");
    service.set_content("feat(ui): Answer without ticket key");
    let output = run_with_jira(&fixture, &module, &server, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        commit_message(&module),
        "feat(ui): Answer without ticket key"
    );
    assert_eq!(service.requests().len(), 1);
    assert!(
        server.requests().is_empty(),
        "keyless service answer asked Jira: {:?}",
        server.requests()
    );
}

#[test]
fn heuristic_message_gets_branch_key_and_jira_type() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-bug");
    staged(&module, "heuristic\n");
    let output = run_with_jira(
        &fixture,
        &module,
        &server,
        &["--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "fix: EXM-12 Update one module");
    assert!(jira_warning_lines(&text, "EXM-12").is_empty(), "{text}");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn service_answer_drops_scope_keeps_bang_body_and_gets_key() {
    let server = JiraServer::start(vec![issue("EXM-12", "User Story")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-story");
    staged(&module, "story\n");
    service.set_content("chore!(ui): update widget.\n\nBody line");
    let output = run_with_jira(&fixture, &module, &server, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        commit_message(&module),
        "feat!: EXM-12 Update widget\n\nBody line"
    );
    assert_eq!(service.requests().len(), 1);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn existing_key_is_not_doubled_and_a_longer_key_survives() {
    let server = JiraServer::start(vec![issue("EXM-12", "Epic")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-existing");
    let cases = [
        ("feat: EXM-12 Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12. Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12: Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12, Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12; Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12! Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12? Update x", "feat: EXM-12 Update x"),
        ("feat: EXM-12", "feat: EXM-12"),
        ("feat: EXM-123 Update x", "feat: EXM-12 EXM-123 Update x"),
    ];
    for (index, (content, expected)) in cases.into_iter().enumerate() {
        staged(&module, &format!("change {index}\n"));
        service.set_content(content);
        let before = server.requests().len();
        let output = run_with_jira(&fixture, &module, &server, &["--auto"], &auto_envs());
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{content}: {text}");
        assert_eq!(commit_message(&module), expected, "{content}");
        assert_eq!(
            server.requests().len(),
            before + 1,
            "{content}: one Jira read"
        );
    }
}

#[test]
fn jira_issue_type_outside_configured_types_uses_the_fallback_type() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    write_tooling(&fixture, "docs, chore", 72, 72);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-typed");
    write_file(&module, "docs/guide.md", "# Guide\n");
    git(&module, &["add", "docs/guide.md"]);
    let output = run_with_jira(
        &fixture,
        &module,
        &server,
        &["--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "chore: EXM-12 Update one docs");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn jira_not_found_warns_once_and_still_commits() {
    let server = JiraServer::start(Vec::new());
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-missing");
    staged(&module, "not found\n");
    let output = run_with_jira(
        &fixture,
        &module,
        &server,
        &["--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "chore: EXM-12 Update one module");
    let warnings = jira_warning_lines(&text, "EXM-12");
    assert_eq!(warnings.len(), 1, "{text}");
    assert!(
        warnings[0].contains("unavailable (http 404); keeping the generated commit type"),
        "{text}"
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn jira_missing_login_warns_once_and_still_commits() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-nologin");
    staged(&module, "no login\n");
    let output = plain_jira_command(&fixture, &module, &["--auto-provider", "heuristic"], &[])
        .output()
        .unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "chore: EXM-12 Update one module");
    let warnings = jira_warning_lines(&text, "EXM-12");
    assert_eq!(warnings.len(), 1, "{text}");
    assert!(
        warnings[0]
            .contains("unavailable (missing authentication); keeping the generated commit type"),
        "{text}"
    );
    assert!(server.requests().is_empty());
}

#[test]
fn jira_timeout_warns_once_and_still_commits() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    server.hold_issue_response();
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-timeout");
    staged(&module, "timeout\n");
    let output = run_with_jira(
        &fixture,
        &module,
        &server,
        &["--auto-provider", "heuristic"],
        &[],
    );
    server.release_issue_response();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "chore: EXM-12 Update one module");
    let warnings = jira_warning_lines(&text, "EXM-12");
    assert_eq!(warnings.len(), 1, "{text}");
    assert!(
        warnings[0].contains("unavailable (timeout); keeping the generated commit type"),
        "{text}"
    );
    assert!(!server.requests().is_empty());
}

#[test]
fn interrupt_during_jira_lookup_leaves_nothing_changed() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    server.hold_issue_response();
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-interrupt");
    staged(&module, "interrupt\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let files_before = files_snapshot(&module);
    let out_path = fixture.temp.path().join("jira-interrupt-out");
    let err_path = fixture.temp.path().join("jira-interrupt-err");
    let mut command =
        auto_commit_command(&fixture, &module, &["--auto-provider", "heuristic"], &[]);
    fixture.with_jira(&mut command, &server.url);
    let mut child = spawn_with_files(command, &out_path, &err_path);
    wait_for_requests(&server, 1);
    send_int(child.id());
    let exit_status = wait_for_child(&mut child, Duration::from_secs(60));
    if exit_status.is_none() {
        let _ = child.kill();
    }
    server.release_issue_response();
    let exit_status = exit_status.expect("interrupted process exited");
    assert_eq!(exit_status.code(), Some(130), "interrupt exit code");
    let text = format!(
        "{}{}",
        fs::read_to_string(&out_path).unwrap_or_default(),
        fs::read_to_string(&err_path).unwrap_or_default()
    );
    assert!(
        text.contains("Commit interrupted before any change"),
        "{text}"
    );
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_before);
    assert_eq!(status(&module), "M  tracked.txt");
}

#[test]
fn ticket_subject_length_limit_shortens_description_and_keeps_key() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    write_tooling(&fixture, "feat, fix, chore", 22, 72);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-short");
    staged(&module, "short\n");
    service.set_content("feat: A very long generated description that must be shortened");
    let output = run_with_jira(&fixture, &module, &server, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let message = commit_message(&module);
    assert!(message.chars().count() <= 22, "{message}");
    assert!(message.starts_with("fix: EXM-12 "), "{message}");
    assert!(message.contains("EXM-12"), "{message}");
    assert!(!message.ends_with('.'), "{message}");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn ticket_subject_limit_refuses_when_type_and_key_cannot_fit() {
    let server = JiraServer::start(vec![issue("EXM-12", "Bug")]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    write_tooling(&fixture, "feat, fix, chore", 10, 72);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-12-refuse");
    staged(&module, "refuse\n");
    service.set_content("feat: Some description");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let files_before = files_snapshot(&module);
    let output = run_with_jira(&fixture, &module, &server, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    let refusal = "Commit subject limit cannot fit the complete tracker key";
    assert_eq!(
        text.lines().filter(|line| line.contains(refusal)).count(),
        1,
        "{text}"
    );
    assert!(!text.contains("Commit message:"), "{text}");
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_before);
    assert_eq!(status(&module), "M  tracked.txt");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn commit_message_source_files_name_no_project() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.is_file() {
                files.push(path);
            }
        }
    }
    files.push(root.join("src/git/config.rs"));
    collect(&root.join("src/git/commit/auto"), &mut files);
    assert!(files.len() > 1, "auto source files were found");
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.to_ascii_lowercase().contains("asma"),
            "{} names one project",
            path.display()
        );
    }
}

//! Generated subjects use the smallest project, hook and AI length limit.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;
use std::process::Output;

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

fn write_tooling(
    fixture: &Fixture,
    subject_max_length: u32,
    ai_subject_max_length: u32,
    hook_subject_max_length: u32,
) {
    fs::create_dir_all(fixture.config.join("orchestration")).unwrap();
    fs::write(
        fixture.config.join("orchestration/tooling.yml"),
        format!(
            "schema_version: 1\ngit:\n  commit_types: [feat, fix, chore]\n  subject_max_length: {subject_max_length}\n  ai_subject_max_length: {ai_subject_max_length}\n  hook_subject_max_length: {hook_subject_max_length}\n  summary_initial: uppercase_ascii\n"
        ),
    )
    .unwrap();
}

fn run_with_jira(fixture: &Fixture, module: &Path, server: &JiraServer, args: &[&str]) -> Output {
    let mut command = auto_commit_command(fixture, module, args, &auto_envs());
    fixture.with_jira(&mut command, &server.url);
    command.output().unwrap()
}

#[test]
fn ai_limit_above_project_limit_shortens_service_answer_without_discarding_it() {
    let server = JiraServer::start(vec![issue("EXM-12", "Epic")]);
    let service = MessageService::start();
    for keyed in [false, true] {
        let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
        configure_commit_message(
            &fixture,
            Some(&service.url),
            None,
            AI_USER_ENV,
            AI_TOKEN_ENV,
        );
        write_tooling(&fixture, 40, 72, 78);
        let module = fixture.module("shared/one");
        if keyed {
            feature(&module, "feat/EXM-12-ai-limit");
        }
        staged(&module, "change\n");
        service.set_content("fix: A generated description that is longer than forty chars");
        let before = service.requests().len();
        let output = run_with_jira(&fixture, &module, &server, &["--auto"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "keyed={keyed}: {text}");
        let message = commit_message(&module);
        assert!(message.chars().count() <= 40, "keyed={keyed}: {message}");
        if keyed {
            assert!(message.starts_with("fix: EXM-12 "), "{message}");
        } else {
            assert!(message.starts_with("fix: "), "{message}");
        }
        assert!(!message.contains("Update one module"), "{message}");
        assert_eq!(
            service.requests().len(),
            before + 1,
            "keyed={keyed}: answer was used"
        );
    }
}

#[test]
fn hook_limit_below_both_shortens_service_answer_with_and_without_key() {
    let server = JiraServer::start(vec![issue("EXM-12", "Epic")]);
    let service = MessageService::start();
    for keyed in [false, true] {
        let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
        configure_commit_message(
            &fixture,
            Some(&service.url),
            None,
            AI_USER_ENV,
            AI_TOKEN_ENV,
        );
        write_tooling(&fixture, 72, 72, 30);
        let module = fixture.module("shared/one");
        if keyed {
            feature(&module, "feat/EXM-12-hook-limit");
        }
        staged(&module, "change\n");
        service.set_content("feat: A generated description that is too long for the hook limit");
        let output = run_with_jira(&fixture, &module, &server, &["--auto"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "keyed={keyed}: {text}");
        let message = commit_message(&module);
        assert!(message.chars().count() <= 30, "keyed={keyed}: {message}");
        if keyed {
            assert!(message.starts_with("feat: EXM-12 "), "{message}");
        } else {
            assert!(message.starts_with("feat: "), "{message}");
        }
        assert!(!message.contains("Update one module"), "{message}");
    }
}

#[test]
fn hook_limit_shortens_heuristic_messages_with_and_without_key() {
    let server = JiraServer::start(vec![issue("EXM-12", "Epic")]);
    for keyed in [false, true] {
        let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
        write_tooling(&fixture, 72, 72, 20);
        let module = fixture.module("shared/one");
        if keyed {
            feature(&module, "feat/EXM-12-heuristic-hook");
        }
        staged(&module, "change\n");
        let output = run_with_jira(
            &fixture,
            &module,
            &server,
            &["--auto-provider", "heuristic"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "keyed={keyed}: {text}");
        let message = commit_message(&module);
        assert!(message.chars().count() <= 20, "keyed={keyed}: {message}");
        if keyed {
            assert!(message.starts_with("chore: EXM-12"), "{message}");
        } else {
            assert!(message.starts_with("chore: Update"), "{message}");
        }
    }
}

#[test]
fn manual_message_is_not_bound_by_generated_limits() {
    let fixture = Fixture::new(&["shared/one"]);
    write_tooling(&fixture, 72, 20, 20);
    let module = fixture.module("shared/one");
    staged(&module, "change\n");
    let manual = "feat: A manual subject longer than twenty characters";
    let output = commit(&fixture, &module, &["-m", manual]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), manual);
}

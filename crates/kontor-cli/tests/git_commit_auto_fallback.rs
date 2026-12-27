//! Automatic commit-message fallbacks, dry-run and interruption behavior.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

#[test]
fn dry_run_service_failure_falls_back_to_heuristic_without_changes() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-58-dry");
    staged(&module, "dry run\n");
    service.set_raw(500, "{\"message\":\"dry failure\"}");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let refs_before = refs_snapshot(&module);
    let files_before = files_snapshot(&module);
    let output = run_auto_commit(&fixture, &module, &["--auto", "--dry-run"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("AI commit message generation failed"),
        "{text}"
    );
    assert_eq!(
        text.lines().filter(|line| line.contains("Reason:")).count(),
        1,
        "{text}"
    );
    assert!(
        text.contains("Reason: commit message service returned HTTP 500: dry failure"),
        "{text}"
    );
    assert!(text.contains("chore: EXM-58 Update one module"), "{text}");
    assert!(text.contains("Dry run complete"), "{text}");
    assert_eq!(service.requests().len(), 1);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(refs_snapshot(&module), refs_before);
    assert_eq!(files_snapshot(&module), files_before);
}

#[cfg(unix)]
#[test]
fn prompt_symlinks_leaving_config_never_reach_service_and_print_one_reason_line() {
    for kind in ["file", "folder"] {
        let fixture = Fixture::new(&["shared/one"]);
        let service = MessageService::start();
        let outside = fixture.temp.path().join("outside-prompts");
        fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("outside.txt");
        fs::write(&outside_file, "OUTSIDE_PROMPT_SECRET").unwrap();
        let prompt_file = if kind == "file" {
            let prompts = fixture.config.join("prompts");
            fs::create_dir_all(&prompts).unwrap();
            std::os::unix::fs::symlink(&outside_file, prompts.join("escape.txt")).unwrap();
            "prompts/escape.txt"
        } else {
            std::os::unix::fs::symlink(&outside, fixture.config.join("escape")).unwrap();
            "escape/outside.txt"
        };
        configure_commit_message(
            &fixture,
            Some(&service.url),
            Some(prompt_file),
            AI_USER_ENV,
            AI_TOKEN_ENV,
        );
        let module = fixture.module("shared/one");
        staged(&module, "fallback after symlink\n");
        service.set_content("feat: Should not be used");
        let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{kind}: {text}");
        assert!(
            service.requests().is_empty(),
            "{kind}: outside prompt was sent: {:?}",
            service.requests()
        );
        assert!(
            !text.contains("OUTSIDE_PROMPT_SECRET"),
            "{kind}: outside text reached output: {text}"
        );
        assert_eq!(
            text.lines()
                .filter(|line| line.trim_start().starts_with("Reason:"))
                .count(),
            1,
            "{kind}: expected one reason line: {text}"
        );
        assert!(
            text.contains("Reason: commit message prompt_file must be inside the config folder"),
            "{kind}: {text}"
        );
        assert_eq!(commit_message(&module), "chore: Update one module");
    }
}

#[test]
fn interrupt_while_service_works_leaves_nothing_changed() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-59-interrupt");
    staged(&module, "interrupt\n");
    service.set_content_held("feat: Too late");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let files_before = files_snapshot(&module);
    let out_path = fixture.temp.path().join("interrupt-out");
    let err_path = fixture.temp.path().join("interrupt-err");
    let mut child = spawn_with_files(
        auto_commit_command(&fixture, &module, &["--auto"], &auto_envs()),
        &out_path,
        &err_path,
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while service.requests().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!service.requests().is_empty(), "service was not called");
    send_int(child.id());
    let exit_status = wait_for_child(&mut child, Duration::from_secs(60));
    if exit_status.is_none() {
        let _ = child.kill();
    }
    service.release_held();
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
fn every_service_and_prompt_failure_falls_back_with_one_reason_line() {
    let service = MessageService::start();
    #[derive(Clone, Copy)]
    enum Case {
        MissingService,
        MissingToken,
        MissingTokenEnv,
        MissingUser,
        PromptOutside,
        PromptAbsolute,
        PromptSymlink,
        HttpError,
        Redirect,
        InvalidJson,
        EmptyContent,
        HugeAnswer,
        NoValidSubject,
        Unreachable,
    }
    let cases = [
        (Case::MissingService, "service is not configured", Some(0)),
        (Case::MissingToken, "is not set", Some(0)),
        (
            Case::MissingTokenEnv,
            "project.commit_message.token_env is not configured",
            Some(0),
        ),
        (Case::MissingUser, "is not set", Some(0)),
        (Case::PromptOutside, "inside the config folder", Some(0)),
        (Case::PromptAbsolute, "inside the config folder", Some(0)),
        (Case::PromptSymlink, "inside the config folder", Some(0)),
        (Case::HttpError, "HTTP 500", Some(1)),
        (Case::Redirect, "refused redirect (HTTP 302)", Some(1)),
        (Case::InvalidJson, "invalid JSON", Some(1)),
        (Case::EmptyContent, "empty content", Some(1)),
        (Case::HugeAnswer, "exceeded 65536 bytes", Some(1)),
        (Case::NoValidSubject, "no valid commit subject", Some(1)),
        (Case::Unreachable, "commit message service", None),
    ];
    for (case, expected, expected_requests) in cases {
        let fixture = Fixture::new(&["shared/one"]);
        let module = fixture.module("shared/one");
        feature(&module, "feat/EXM-60-fallback");
        staged(&module, "fallback\n");
        let mut envs: Vec<(&str, &str)> = auto_envs().to_vec();
        let mut expected_redirects = service.redirect_hits();
        match case {
            Case::MissingService => {
                configure_commit_message(&fixture, None, None, AI_USER_ENV, AI_TOKEN_ENV);
            }
            Case::MissingToken => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                envs.retain(|(key, _)| *key != AI_TOKEN_ENV);
            }
            Case::MissingTokenEnv => {
                configure_commit_message_without_token_env(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                );
                envs.retain(|(key, _)| *key != AI_USER_ENV);
            }
            Case::MissingUser => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                envs.retain(|(key, _)| *key != AI_USER_ENV);
            }
            Case::PromptOutside => {
                write_file(fixture.temp.path(), "outside.txt", "outside prompt");
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    Some("../outside.txt"),
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
            }
            Case::PromptAbsolute => {
                let outside = fixture.temp.path().join("outside.txt");
                fs::write(&outside, "outside prompt").unwrap();
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    Some(outside.to_str().unwrap()),
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
            }
            Case::PromptSymlink => {
                let outside = fixture.temp.path().join("outside.txt");
                fs::write(&outside, "outside prompt").unwrap();
                let prompts = fixture.config.join("prompts");
                fs::create_dir_all(&prompts).unwrap();
                std::os::unix::fs::symlink(&outside, prompts.join("escape.txt")).unwrap();
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    Some("prompts/escape.txt"),
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
            }
            Case::HttpError => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                service.set_raw(
                    500,
                    &format!(
                        "{{\"message\":\"denied {AI_USER_EMAIL} {AI_TOKEN} {AI_HEADER} {AI_BASIC}\"}}"
                    ),
                );
            }
            Case::Redirect => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                expected_redirects = service.redirect_hits();
                service.set_redirect();
            }
            Case::InvalidJson => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                service.set_raw(200, "{not json");
            }
            Case::EmptyContent => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                service.set_raw(200, "{\"content\":\"   \"}");
            }
            Case::HugeAnswer => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                service.set_raw(200, &format!("{{\"content\":\"{}\"}}", "x".repeat(70_000)));
            }
            Case::NoValidSubject => {
                configure_commit_message(
                    &fixture,
                    Some(&service.url),
                    None,
                    AI_USER_ENV,
                    AI_TOKEN_ENV,
                );
                service.set_content("Just commentary\nno conventional line");
            }
            Case::Unreachable => {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                drop(listener);
                let url = format!("http://127.0.0.1:{port}/generate-commit");
                configure_commit_message(&fixture, Some(&url), None, AI_USER_ENV, AI_TOKEN_ENV);
            }
        }
        service.clear_requests();
        let output = run_auto_commit(&fixture, &module, &["--dry-run"], &envs);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{expected}: {text}");
        assert!(
            text.contains("AI commit message generation failed"),
            "{expected}: {text}"
        );
        assert_eq!(
            text.lines().filter(|line| line.contains("Reason:")).count(),
            1,
            "{expected}: {text}"
        );
        assert!(text.contains(expected), "{expected}: {text}");
        assert!(
            text.contains("chore: EXM-60 Update one module"),
            "{expected}: {text}"
        );
        if matches!(case, Case::MissingTokenEnv) {
            assert!(
                text.lines().any(|line| {
                    line.trim() == "Reason: project.commit_message.token_env is not configured"
                }),
                "{expected}: {text}"
            );
        }
        if let Some(count) = expected_requests {
            assert_eq!(service.requests().len(), count, "{expected}");
        }
        if matches!(case, Case::Redirect) {
            assert_eq!(
                service.redirect_hits(),
                expected_redirects,
                "redirect followed"
            );
        }
        if matches!(case, Case::HugeAnswer) {
            assert!(text.len() < 5000, "oversized answer leaked: {}", text.len());
        }
        for secret in [AI_TOKEN, AI_BASIC, AI_HEADER] {
            assert!(!text.contains(secret), "{expected} leaked {secret}: {text}");
        }
        if matches!(case, Case::HttpError) {
            assert!(
                text.contains(AI_USER_EMAIL),
                "{expected} must keep user e-mail readable: {text}"
            );
        }
    }
}

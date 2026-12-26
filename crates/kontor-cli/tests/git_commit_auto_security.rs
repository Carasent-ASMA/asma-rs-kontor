//! Auto commit answer safety, secret handling and refusal-before-service order.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn commit_count(repo: &Path) -> usize {
    git(repo, &["rev-list", "--count", "HEAD"]).parse().unwrap()
}

#[test]
fn answer_controls_quotes_fences_and_hooks_are_data_not_commands() {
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
    feature(&module, "feat/EXM-55-answer");
    staged(&module, "answer data\n");
    let hook_log = fixture.temp.path().join("answer-hook-ran");
    install_hook(
        &module,
        "pre-commit",
        &format!("printf ran > '{}'", hook_log.display()),
    );
    service.set_content(
        "Here is the message:\n```text\n\"fix(ui): handle data.\"\nBody \x1b[31mred\x1b[0m\nCo-Authored-By: Bot <bot@example.invalid>\n--amend\n--no-verify\n```\n",
    );
    let before_count = commit_count(&module);
    let old_head = head(&module);
    let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(hook_log.is_file(), "pre-commit hook ran");
    assert_eq!(commit_count(&module), before_count + 1, "no amend happened");
    assert_eq!(git(&module, &["rev-parse", "HEAD^"]), old_head);
    let message = commit_message(&module);
    assert!(
        message.starts_with("fix: EXM-55 Handle data\n"),
        "{message}"
    );
    assert!(message.contains("Body"), "{message}");
    assert!(message.contains("red"), "{message}");
    assert!(message.contains("--amend"), "{message}");
    assert!(message.contains("--no-verify"), "{message}");
    assert!(!message.contains('\u{1b}'), "{message}");
    assert!(!message.contains("Here is the message"), "{message}");
    assert!(!message.contains("```"), "{message}");
    assert!(
        !message.to_ascii_lowercase().contains("co-authored-by"),
        "{message}"
    );
    assert!(!message.contains("\"fix(ui)"), "{message}");
    assert!(!module.join("INJECTED").exists());
}

#[test]
fn service_failure_reasons_keep_user_readable_and_never_print_the_token() {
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
    let cases = [
        (
            500,
            format!("{{\"message\":\"denied {JIRA_EMAIL} token {JIRA_TOKEN}\"}}"),
        ),
        (200, format!("not json {JIRA_EMAIL} {JIRA_TOKEN}")),
        (302, format!("redirect {JIRA_EMAIL} {JIRA_TOKEN}")),
    ];
    for (index, (status, body)) in cases.into_iter().enumerate() {
        staged(&module, &format!("secret reason {index}\n"));
        service.set_raw(status, &body);
        let mut command = auto_commit_command(&fixture, &module, &["--auto"], &auto_envs());
        fixture.with_jira(&mut command, &service.url);
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = format!("{stdout}{stderr}");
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
            !stdout.contains(JIRA_TOKEN),
            "stdout leaked token: {stdout}"
        );
        assert!(
            !stderr.contains(JIRA_TOKEN),
            "stderr leaked token: {stderr}"
        );
        if status == 500 {
            assert!(text.contains("HTTP 500"), "{text}");
            assert!(
                text.contains(JIRA_EMAIL),
                "user e-mail must be readable: {text}"
            );
            assert!(text.contains("[redacted]"), "{text}");
        }
    }
}

#[test]
fn login_and_header_stay_out_of_output_hooks_and_git_children() {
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
    feature(&module, "feat/EXM-56-secrets");
    staged(&module, "secret env test\n");
    service.set_raw(
        500,
        &format!(
            "{{\"message\":\"denied for {AI_USER_EMAIL} token {AI_TOKEN} header {AI_HEADER} login {AI_BASIC}\"}}"
        ),
    );
    let hook_log = fixture.temp.path().join("hook-env.log");
    install_hook(
        &module,
        "pre-commit",
        &format!(
            "printf 'hook ran\\n' >> '{0}'\nenv | grep -E 'KONTOR_TEST_AI|JIRA_' >> '{0}' || true",
            hook_log.display()
        ),
    );
    let git_log = fixture.temp.path().join("git-child.log");
    let wrapper = install_wrapper(
        &fixture,
        r#"
try:
    log = os.environ.get("KONTOR_TEST_GIT_LOG")
    if log:
        with open(log, "a", encoding="utf-8") as handle:
            handle.write("ARGV " + repr(args) + "\n")
            for name in ("KONTOR_TEST_AI_USER", "KONTOR_TEST_AI_TOKEN", "JIRA_EMAIL", "JIRA_API_TOKEN"):
                value = os.environ.get(name)
                if value is not None:
                    handle.write("ENV " + name + "=" + value + "\n")
except Exception:
    pass
"#,
    );
    let mut command =
        commit_command_with_path(&fixture, &module, &wrapper, &["--auto", "--verbose"]);
    for (key, value) in auto_envs() {
        command.env(key, value);
    }
    command
        .env("JIRA_EMAIL", "jira-secret@example.invalid")
        .env("JIRA_API_TOKEN", "jira-secret-token")
        .env("KONTOR_TEST_GIT_LOG", &git_log);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("HTTP 500"), "{text}");
    assert!(text.contains("Reason:"), "{text}");
    for readable in [AI_USER_EMAIL, AI_USER_NAME] {
        assert!(
            text.contains(readable),
            "output must keep {readable} readable: {text}"
        );
    }
    for secret in [AI_TOKEN, AI_BASIC, AI_HEADER, "jira-secret-token"] {
        assert!(!text.contains(secret), "output leaked {secret}: {text}");
    }
    assert!(
        !text.contains("jira-secret@example.invalid"),
        "unrelated Jira e-mail should not appear in this output: {text}"
    );
    let hook_text = fs::read_to_string(&hook_log).unwrap();
    assert!(hook_text.contains("hook ran"), "{hook_text}");
    for name in [
        AI_USER_ENV,
        AI_TOKEN_ENV,
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        AI_USER_EMAIL,
        AI_TOKEN,
        AI_BASIC,
        AI_HEADER,
    ] {
        assert!(
            !hook_text.contains(name),
            "hook env leaked {name}: {hook_text}"
        );
    }
    let git_text = fs::read_to_string(&git_log).unwrap();
    assert!(git_text.contains("ARGV"), "wrapper was used");
    assert!(git_text.contains("commit"), "commit git call was logged");
    for name in [
        AI_USER_ENV,
        AI_TOKEN_ENV,
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        AI_USER_EMAIL,
        AI_TOKEN,
        AI_BASIC,
        AI_HEADER,
    ] {
        assert!(
            !git_text.contains(name),
            "git child leaked {name}: {git_text}"
        );
    }
}

#[test]
fn token_value_under_another_name_is_removed_from_hook_environment() {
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
    staged(&module, "token copy test\n");
    let env_log = fixture.temp.path().join("token-copy-env.log");
    install_hook(
        &module,
        "pre-commit",
        &format!("env > '{}'", env_log.display()),
    );
    service.set_content("feat: Token copy");
    let mut command = auto_commit_command(&fixture, &module, &["--auto"], &auto_envs());
    command
        .env("KONTOR_TEST_SECOND_TOKEN", AI_TOKEN)
        .env("KONTOR_TEST_TRAILING_TOKEN", format!("{AI_TOKEN}\n"))
        .env(
            "KONTOR_TEST_PREFIX_TOKEN",
            format!("prefix-{AI_TOKEN}-suffix"),
        )
        .env("KONTOR_TEST_UNRELATED", "kept")
        .env("KONTOR_TEST_USER_COPY", AI_USER_EMAIL);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let env = fs::read_to_string(&env_log).unwrap();
    assert!(!env.contains(AI_TOKEN), "token value leaked:\n{env}");
    for name in [
        AI_TOKEN_ENV,
        AI_USER_ENV,
        "KONTOR_TEST_SECOND_TOKEN",
        "KONTOR_TEST_TRAILING_TOKEN",
        "KONTOR_TEST_PREFIX_TOKEN",
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
    ] {
        assert!(
            !env.lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} leaked:\n{env}"
        );
    }
    assert!(
        env.lines().any(|line| line == "KONTOR_TEST_UNRELATED=kept"),
        "unrelated variable was removed:\n{env}"
    );
    assert!(
        env.lines()
            .any(|line| line == format!("KONTOR_TEST_USER_COPY={AI_USER_EMAIL}")),
        "user value must not be scrubbed by value:\n{env}"
    );
}

#[test]
fn empty_token_value_removes_no_other_environment_variable() {
    let fixture = Fixture::new(&["shared/one"]);
    configure_commit_message(
        &fixture,
        Some("http://127.0.0.1:9/unused"),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    staged(&module, "empty token test\n");
    let env_log = fixture.temp.path().join("empty-token-env.log");
    install_hook(
        &module,
        "pre-commit",
        &format!("env > '{}'", env_log.display()),
    );
    let mut command = auto_commit_command(
        &fixture,
        &module,
        &["--auto-provider", "heuristic"],
        &[(AI_USER_ENV, AI_USER_EMAIL), (AI_TOKEN_ENV, "")],
    );
    command
        .env("KONTOR_TEST_EMPTY", "")
        .env("KONTOR_TEST_UNRELATED", "kept");
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let env = fs::read_to_string(&env_log).unwrap();
    assert!(
        env.lines().any(|line| line == "KONTOR_TEST_EMPTY="),
        "empty value variable was removed:\n{env}"
    );
    assert!(
        env.lines().any(|line| line == "KONTOR_TEST_UNRELATED=kept"),
        "unrelated variable was removed:\n{env}"
    );
    assert!(
        !env.lines()
            .any(|line| line.starts_with(&format!("{AI_TOKEN_ENV}="))),
        "configured token name leaked:\n{env}"
    );
}

#[test]
fn normal_commit_refusals_happen_before_any_service_request() {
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
    feature(&module, "feat/EXM-57-refusals");
    staged(&module, "refusal\n");
    let old_head = head(&module);
    let output = run_auto_commit(
        &fixture,
        &module,
        &["-m", "feat: Manual", "--auto"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("--auto cannot be combined with --message"),
        "{text}"
    );
    assert_eq!(head(&module), old_head);
    assert!(service.requests().is_empty());

    let protected = Fixture::new(&["shared/one"]);
    configure_commit_message(
        &protected,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let protected_module = protected.module("shared/one");
    staged(&protected_module, "protected\n");
    let old_head = head(&protected_module);
    let output = run_auto_commit(
        &protected,
        &protected_module,
        &["--auto", "--push"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Push blocked by policy"), "{text}");
    assert!(text.contains("protected"), "{text}");
    assert_eq!(head(&protected_module), old_head);
    assert!(
        service.requests().is_empty(),
        "push refusal called the service"
    );

    let clean = Fixture::new(&["shared/one"]);
    configure_commit_message(&clean, Some(&service.url), None, AI_USER_ENV, AI_TOKEN_ENV);
    let clean_module = clean.module("shared/one");
    let old_head = head(&clean_module);
    let output = run_auto_commit(&clean, &clean_module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("No changes to commit"), "{text}");
    assert_eq!(head(&clean_module), old_head);
    assert!(
        service.requests().is_empty(),
        "empty tree called the service"
    );
}

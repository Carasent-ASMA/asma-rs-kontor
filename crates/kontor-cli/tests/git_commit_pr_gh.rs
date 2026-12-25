//! GitHub CLI login choice, terminal sanitization and lost-answer recovery for
//! the pull-request step of `kontor git commit`.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

fn module_with_github(fixture: &Fixture) -> PathBuf {
    let module = fixture.module("shared/one");
    use_github_origin(&module, fixture, "example/one");
    module
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn calls_starting(gh: &FakeGh, prefix: &[&str]) -> Vec<GhInvocation> {
    gh.invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .iter()
                .zip(prefix)
                .all(|(actual, expected)| actual == expected)
                && call.argv.len() >= prefix.len()
        })
        .collect()
}

fn env_value<'a>(call: &'a GhInvocation, name: &str) -> &'a Value {
    &call.env[name]
}

fn prepare_push_pr(module: &Path, branch: &str) {
    git(module, &["switch", "-q", "-c", branch]);
    staged(module, "change\n");
}

#[test]
fn github_login_environment_matches_the_present_command_without_leaking() {
    struct Case {
        name: &'static str,
        interactive: bool,
        envs: Vec<(&'static str, &'static str)>,
        expected: [Option<&'static str>; 3],
    }
    let cases = [
        Case {
            name: "interactive",
            interactive: true,
            envs: vec![
                ("GH_TOKEN", "gh-token"),
                ("GITHUB_TOKEN", "github-token"),
                ("COPILOT_GITHUB_TOKEN", "copilot-token"),
            ],
            expected: [None, None, None],
        },
        Case {
            name: "gh-token-wins",
            interactive: false,
            envs: vec![
                ("GH_TOKEN", "  gh-token  "),
                ("GITHUB_TOKEN", "github-token"),
                ("COPILOT_GITHUB_TOKEN", "copilot-token"),
            ],
            expected: [Some("gh-token"), None, Some("copilot-token")],
        },
        Case {
            name: "github-token-wins",
            interactive: false,
            envs: vec![
                ("GH_TOKEN", "   "),
                ("GITHUB_TOKEN", "  github-token  "),
                ("COPILOT_GITHUB_TOKEN", "copilot-token"),
            ],
            expected: [None, Some("github-token"), Some("copilot-token")],
        },
        Case {
            name: "copilot-fills-both",
            interactive: false,
            envs: vec![("COPILOT_GITHUB_TOKEN", "  copilot-token  ")],
            expected: [
                Some("copilot-token"),
                Some("copilot-token"),
                Some("  copilot-token  "),
            ],
        },
        Case {
            name: "no-token",
            interactive: false,
            envs: Vec::new(),
            expected: [None, None, None],
        },
    ];
    for case in cases {
        let fixture = Fixture::new(&["shared/one"]);
        let gh = FakeGh::install(&fixture);
        if case.interactive {
            gh.configure(json!({"persistent": {"auth status": {"exit": 0}}}));
        }
        let module = module_with_github(&fixture);
        prepare_push_pr(&module, "feat/EXM-20-login");
        let output = gh.commit_with_env(
            &fixture,
            &module,
            &case.envs,
            &["-m", "feat: Login", "--push", "--create-pr"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{}: {text}", case.name);
        for (_name, token) in &case.envs {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                assert!(
                    !text.contains(trimmed),
                    "{}: leaked {token}: {text}",
                    case.name
                );
            }
        }
        let invocations = gh.invocations();
        assert!(invocations.len() >= 4, "{}: {invocations:?}", case.name);
        let auth = calls_starting(&gh, &["auth", "status"]);
        assert!(!auth.is_empty(), "{}", case.name);
        for call in &auth {
            for name in ["GH_TOKEN", "GITHUB_TOKEN", "COPILOT_GITHUB_TOKEN"] {
                assert!(
                    env_value(call, name).is_null(),
                    "{}: auth status must not see {name}: {call:?}",
                    case.name
                );
            }
        }
        let pr_create = calls_starting(&gh, &["pr", "create"]);
        assert_eq!(pr_create.len(), 1, "{}: {invocations:?}", case.name);
        let call = &pr_create[0];
        for (name, expected) in ["GH_TOKEN", "GITHUB_TOKEN", "COPILOT_GITHUB_TOKEN"]
            .into_iter()
            .zip(case.expected)
        {
            let actual = env_value(call, name).as_str();
            assert_eq!(actual, expected, "{} {name}: {call:?}", case.name);
        }
    }
}

#[test]
fn github_failure_text_control_chars_and_tokens_are_sanitized() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-sanitize");
    gh.set_command(
        "pr create",
        json!([{
            "exit": 3,
            "stderr": "failed \u{1b}[31mred\u{7} gh-secret-token\nsecond line\n"
        }]),
    );
    let output = gh.commit_with_env(
        &fixture,
        &module,
        &[("GH_TOKEN", "gh-secret-token")],
        &["-m", "feat: Sanitize", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(3), "{text}");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{7}'), "{text:?}");
    assert!(!text.contains("gh-secret-token"), "{text}");
    assert!(text.contains("failed"), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
    assert!(text.contains("GitHub PR creation failed"), "{text}");
    assert!(text.contains("Pull request state is unknown"), "{text}");
    assert!(
        text.contains("Commit and push already completed for shared/one"),
        "{text}"
    );
}

#[test]
fn github_url_with_control_chars_is_sanitized_on_success() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-url");
    gh.set_command(
        "pr create",
        json!([{
            "exit": 0,
            "stdout": "https://github.com/example/one/pull/9\u{1b}[31mgh-secret-token\u{7}\n"
        }]),
    );
    let output = gh.commit_with_env(
        &fixture,
        &module,
        &[("GH_TOKEN", "gh-secret-token")],
        &["-m", "feat: Url", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text:?}");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{7}'), "{text:?}");
    assert!(!text.contains("gh-secret-token"), "{text}");
    assert!(
        text.contains("Created GitHub PR: https://github.com/example/one/pull/9 [31m[redacted]"),
        "{text}"
    );
}

#[test]
fn lost_pr_create_answer_recovers_open_without_retrying_create() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-lost-open");
    gh.set_command(
        "pr list open",
        json!([
            {"exit": 0, "stdout": "[]"},
            {
                "exit": 0,
                "stdout": "[{\"url\":\"https://github.com/example/one/pull/99\",\"title\":\"EXM-20 Lost\",\"number\":99}]\n"
            }
        ]),
    );
    gh.set_command(
        "pr create",
        json!([{"exit": 1, "stderr": "connection reset after request"}]),
    );
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Lost", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Pull request is open: https://github.com/example/one/pull/99"),
        "{text}"
    );
    assert!(
        text.contains("Commit flow complete for shared/one"),
        "{text}"
    );
    assert_eq!(calls_starting(&gh, &["pr", "create"]).len(), 1);
    assert!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/feat/EXM-20-lost-open"
        )
        .is_some()
    );
}

#[test]
fn lost_pr_create_answer_recovers_merged_state() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    let head_oid = feature_with_commit(&module, "feat/EXM-20-lost-merged", "feat: Lost merged");
    let merged = json!({
        "exit": 0,
        "stdout": format!(
            "[{{\"url\":\"https://github.com/example/one/pull/77\",\"number\":77,\"headRefOid\":\"{head_oid}\"}}]\n"
        )
    });
    gh.set_command(
        "pr list open",
        json!([{"exit": 0, "stdout": "[]"}, {"exit": 0, "stdout": "[]"}]),
    );
    gh.set_command(
        "pr list merged",
        json!([{"exit": 0, "stdout": "[]"}, merged]),
    );
    gh.set_command("pr create", json!([{"exit": 1, "stderr": "lost answer"}]));
    let output = gh.commit(
        &fixture,
        &module,
        &["--push", "--create-pr", "--pr-title", "EXM-20 Lost merged"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("GitHub PR already merged: https://github.com/example/one/pull/77"),
        "{text}"
    );
    assert_eq!(calls_starting(&gh, &["pr", "create"]).len(), 1);
}

#[test]
fn lost_pr_create_answer_unknown_reports_check_and_exit_code() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-lost-unknown");
    gh.set_command(
        "pr list open",
        json!([{"exit": 0, "stdout": "[]"}, {"exit": 0, "stdout": "[]"}]),
    );
    gh.set_command(
        "pr list merged",
        json!([{"exit": 0, "stdout": "[]"}, {"exit": 0, "stdout": "[]"}]),
    );
    gh.set_command(
        "pr create",
        json!([{"exit": 7, "stderr": "gateway lost the answer"}]),
    );
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Unknown", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(7), "{text}");
    assert!(text.contains("GitHub PR creation failed"), "{text}");
    assert!(text.contains("gateway lost the answer"), "{text}");
    assert!(
        text.contains(
            "Pull request state is unknown for example/one branch 'feat/EXM-20-lost-unknown'"
        ),
        "{text}"
    );
    assert!(text.contains("Check: gh pr list --repo example/one --head feat/EXM-20-lost-unknown --base master --state all"), "{text}");
    assert!(
        text.contains(
            "Commit and push already completed for shared/one; no pull request was confirmed open"
        ),
        "{text}"
    );
    assert_eq!(calls_starting(&gh, &["pr", "create"]).len(), 1);
}

#[test]
fn pr_create_killed_gh_answer_recovers_open_and_exits_zero() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-killed");
    gh.set_command(
        "pr list open",
        json!([
            {"exit": 0, "stdout": "[]"},
            {
                "exit": 0,
                "stdout": "[{\"url\":\"https://github.com/example/one/pull/100\",\"title\":\"EXM-20 Killed\",\"number\":100}]\n"
            }
        ]),
    );
    gh.set_command("pr create", json!([{"kill": 9}]));
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Killed", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Pull request is open: https://github.com/example/one/pull/100"),
        "{text}"
    );
    assert!(
        text.contains("Commit flow complete for shared/one"),
        "{text}"
    );
    assert_eq!(calls_starting(&gh, &["pr", "create"]).len(), 1);
}

#[test]
fn lost_pr_create_answer_recovers_open_and_applies_the_status_change() {
    let server = JiraServer::start(vec![jira_issue(
        500,
        "EXM-20",
        "Bug",
        "Recovered transition",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions(
        "EXM-20",
        vec![json!({
            "id": "41",
            "name": "In Review",
            "to": {"name": "In Review", "statusCategory": {"key": "indeterminate", "name": "In Review"}}
        })],
    );
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-recovered");
    gh.set_command(
        "pr list open",
        json!([
            {"exit": 0, "stdout": "[]"},
            {
                "exit": 0,
                "stdout": "[{\"url\":\"https://github.com/example/one/pull/102\",\"title\":\"EXM-20 Recovered\",\"number\":102}]\n"
            }
        ]),
    );
    gh.set_command(
        "pr create",
        json!([{"exit": 1, "stderr": "connection reset"}]),
    );
    let mut command = gh.command(&fixture, &module);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("commit")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args([
            "-m",
            "feat: Recovered",
            "--push",
            "--create-pr",
            "--transition",
            "In Review",
        ]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Pull request is open: https://github.com/example/one/pull/102"),
        "{text}"
    );
    assert_eq!(server.changes().len(), 1, "{:?}", server.changes());
    assert!(
        text.contains("Jira issue transitioned: EXM-20 -> In Review (In Review)"),
        "{text}"
    );
}

#[test]
fn ctrl_c_during_pr_create_ends_at_once_and_reports_unknown_without_retry() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    prepare_push_pr(&module, "feat/EXM-20-interrupt");
    gh.set_command(
        "pr create",
        json!([{"exit": 0, "sleep": 30, "stdout": "https://github.com/example/one/pull/101\n"}]),
    );
    let child = gh.spawn_commit(
        &fixture,
        &module,
        &["-m", "feat: Interrupt", "--push", "--create-pr"],
    );
    gh.wait_for_call(&["pr", "create"]);
    let started = Instant::now();
    send_int(child.id());
    let output = child.wait_with_output().unwrap();
    let elapsed = started.elapsed();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(130), "{text}");
    assert!(elapsed < Duration::from_secs(5), "took {elapsed:?}");
    assert!(
        text.contains("Commit and push already completed for shared/one; PR step interrupted"),
        "{text}"
    );
    assert!(
        text.contains(
            "Pull request state is unknown for example/one branch 'feat/EXM-20-interrupt'"
        ),
        "{text}"
    );
    assert!(text.contains("Check: gh pr list --repo example/one --head feat/EXM-20-interrupt --base master --state all"), "{text}");
    assert_eq!(calls_starting(&gh, &["pr", "create"]).len(), 1);
    let open_lists = gh
        .invocations()
        .into_iter()
        .filter(|call| {
            call.argv.starts_with(&["pr".to_owned(), "list".to_owned()])
                && call
                    .argv
                    .windows(2)
                    .any(|pair| pair[0] == "--state" && pair[1] == "open")
        })
        .count();
    assert_eq!(open_lists, 1, "no recovery read after interrupt");
}
